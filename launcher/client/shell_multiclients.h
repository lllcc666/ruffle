#pragma once

// Local MultiClients TCP protocol server used by the original launcher flow.
// Client.swf (login/Login.swf) reads version/config.txt and connects to a
// local launcher socket; this header implements the server side of that
// 10-byte little-endian framed protocol plus the supporting state machine.
// It never writes game files and only ever binds loopback addresses.

#include <winsock2.h>
#include <ws2tcpip.h>
#include <iphlpapi.h>
#include "shell_users_store.h"

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <functional>
#include <mutex>
#include <string>
#include <thread>
#include <utility>
#include <vector>

namespace shell_multiclients {

inline constexpr uint16_t kDefaultPort = 8888;
inline constexpr size_t kHeaderSize = 10;
inline constexpr uint32_t kMaxPacketSize = 1048576;

enum MultiClientsCmd : int16_t {
    kCmdGetPid = 100,
    kCmdGetUserInfoList = 101,
    kCmdSendUserInfo = 102,
    kCmdChangeClientWindow = 103,
    kCmdRemoveClosedClient = 104,
    kCmdAddNewClient = 105,
    kCmdCloseTargetClient = 106,
    kCmdRefresh = 108,
    kCmdActivate = 112,
    kCmdDeactivate = 113,
    kCmdRestoredFromDeactivate = 114,
    kCmdSwitchToNext = 115,
    kCmdSwitchToLast = 116,
    kCmdRearrangeClientList = 117,
    kCmdSetPanelToRight = 119,
    kCmdSignTeam = 120,
    kCmdJoinTeam = 121,
    kCmdInviteTeamMember = 122,
    kCmdFastEscape = 123,
    kCmdTeamChangeAttr = 124,
    kCmdTeamUseChangeCard = 125,
    kCmdProtocolVersion = 131,
};

// ---------------------------------------------------------------------------
// Little-endian helpers
// ---------------------------------------------------------------------------

inline void AppendU16LE(std::string& out, uint16_t v) {
    out.push_back(static_cast<char>(v & 0xFF));
    out.push_back(static_cast<char>((v >> 8) & 0xFF));
}
inline void AppendI16LE(std::string& out, int16_t v) { AppendU16LE(out, static_cast<uint16_t>(v)); }
inline void AppendU32LE(std::string& out, uint32_t v) {
    out.push_back(static_cast<char>(v & 0xFF));
    out.push_back(static_cast<char>((v >> 8) & 0xFF));
    out.push_back(static_cast<char>((v >> 16) & 0xFF));
    out.push_back(static_cast<char>((v >> 24) & 0xFF));
}
inline void AppendI32LE(std::string& out, int32_t v) { AppendU32LE(out, static_cast<uint32_t>(v)); }

inline uint16_t ReadU16LE(const uint8_t* p) {
    return static_cast<uint16_t>(p[0] | (static_cast<uint16_t>(p[1]) << 8));
}
inline uint32_t ReadU32LE(const uint8_t* p) {
    return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
           (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}

struct Packet {
    uint32_t pid = 0;
    int16_t cmd = 0;
    std::string payload;
};

enum class ParseResult { NeedMore, Ok, Invalid };

inline std::string EncodePacket(uint32_t pid, int16_t cmd, const std::string& payload) {
    std::string out;
    out.reserve(kHeaderSize + payload.size());
    AppendU32LE(out, static_cast<uint32_t>(kHeaderSize + payload.size()));
    AppendU32LE(out, pid);
    AppendI16LE(out, cmd);
    out += payload;
    return out;
}

// Parses one packet from the front of buf. On Ok, consumed is the packet
// size. Invalid means the length prefix is out of range (caller should drop
// the connection or clear the buffer).
inline ParseResult TryParsePacket(const uint8_t* data, size_t size, Packet& out, size_t& consumed) {
    consumed = 0;
    if (size < 4) return ParseResult::NeedMore;
    const uint32_t total = ReadU32LE(data);
    if (total < kHeaderSize || total > kMaxPacketSize) return ParseResult::Invalid;
    if (size < total) return ParseResult::NeedMore;
    out.pid = ReadU32LE(data + 4);
    out.cmd = static_cast<int16_t>(ReadU16LE(data + 8));
    out.payload.assign(reinterpret_cast<const char*>(data + kHeaderSize), total - kHeaderSize);
    consumed = total;
    return ParseResult::Ok;
}

// ---------------------------------------------------------------------------
// Config (read-only)
// ---------------------------------------------------------------------------

struct LocalSocketConfig {
    std::string ip = "127.0.0.1";
    uint16_t port = kDefaultPort;
};

inline std::string TrimAscii(const std::string& s) {
    size_t b = 0, e = s.size();
    while (b < e && (s[b] == ' ' || s[b] == '\t' || s[b] == '\r' || s[b] == '\n')) ++b;
    while (e > b && (s[e - 1] == ' ' || s[e - 1] == '\t' || s[e - 1] == '\r' || s[e - 1] == '\n')) --e;
    return s.substr(b, e - b);
}

// Only loopback IPv4 literals are accepted; anything else falls back to
// 127.0.0.1 so the server can never bind a non-local address from config.
inline std::string SanitizeLoopbackIp(const std::string& raw) {
    in_addr addr{};
    if (inet_pton(AF_INET, raw.c_str(), &addr) != 1) return "127.0.0.1";
    const uint8_t first = (ntohl(addr.s_addr) >> 24) & 0xFF;
    if (first != 127) return "127.0.0.1";
    char buf[16] = {};
    inet_ntop(AF_INET, &addr, buf, sizeof(buf));
    return buf;
}

inline LocalSocketConfig ReadLocalSocketConfig(const std::filesystem::path& gameDir) {
    LocalSocketConfig cfg;
    const std::filesystem::path file = gameDir / L"version" / L"config.txt";
    std::ifstream in(file, std::ios::binary);
    if (!in) return cfg;
    std::string line;
    while (std::getline(in, line)) {
        const size_t eq = line.find('=');
        if (eq == std::string::npos) continue;
        const std::string key = TrimAscii(line.substr(0, eq));
        const std::string val = TrimAscii(line.substr(eq + 1));
        if (key == "LocalSocketServerIp") {
            cfg.ip = SanitizeLoopbackIp(val);
        } else if (key == "LocalSocketServerPort") {
            bool digits = !val.empty();
            for (char c : val) digits = digits && (c >= '0' && c <= '9');
            if (digits) {
                const unsigned long v = std::strtoul(val.c_str(), nullptr, 10);
                cfg.port = (v >= 1 && v <= 65535) ? static_cast<uint16_t>(v) : kDefaultPort;
            }
        }
    }
    return cfg;
}

// ---------------------------------------------------------------------------
// SEND_USERINFO payload
//   int32_le pid, uint32_le userID, uint8 nickLen, nick (UTF-8),
//   uint8 level, uint32_le color, int16_le profession,
//   uint8 clothesCount, clothesCount * uint32_le clothes,
//   AS3 writeUTF showerClothInfo (uint16_be byte length + UTF-8 bytes),
//   uint8 senderLoginState
// ---------------------------------------------------------------------------

struct ClientUserInfo {
    uint32_t pid = 0;
    uint32_t userID = 0;
    std::string nick;
    uint32_t level = 0;
    int32_t profession = 0;
    uint32_t color = 0;
    uint32_t clothesCount = 0;
    std::vector<uint32_t> clothes;
    std::string showerClothInfo;
    std::string clothesRaw;
    uint32_t loginState = 0;  // 0 = LOGIN, 1 = ENTERED_MAP
    std::string rawBytes;     // full payload, echoed verbatim in GET_USERINFO_LIST
    bool valid = false;
};

inline bool ParseSendUserInfo(const std::string& payload, ClientUserInfo& out) {
    const auto* p = reinterpret_cast<const uint8_t*>(payload.data());
    const size_t n = payload.size();
    size_t off = 0;
    auto need = [&](size_t k) { return off + k <= n; };
    out = ClientUserInfo{};
    if (!need(4 + 4 + 1)) return false;
    out.pid = ReadU32LE(p + off); off += 4;
    out.userID = ReadU32LE(p + off); off += 4;
    const size_t nickLen = p[off++];
    if (!need(nickLen + 1 + 2 + 4 + 1 + 1)) return false;
    out.nick.assign(reinterpret_cast<const char*>(p + off), nickLen);
    off += nickLen;
    out.level = p[off++];
    out.color = ReadU32LE(p + off); off += 4;
    out.profession = static_cast<int16_t>(ReadU16LE(p + off)); off += 2;
    out.clothesCount = p[off++];
    if (off >= n) return false;  // at least the trailing loginState byte
    if (off + out.clothesCount * 4 + 2 + 1 > n) return false;  // truncated clothes area
    out.clothes.reserve(out.clothesCount);
    for (uint32_t i = 0; i < out.clothesCount; ++i) {
        out.clothes.push_back(ReadU32LE(p + off));
        off += 4;
    }
    // AS3 ByteArray.writeUTF length is a big-endian uint16. Only trust it
    // when it exactly fills the bytes before the trailing loginState;
    // otherwise keep showerClothInfo empty instead of rejecting the packet.
    const uint16_t showerLen = static_cast<uint16_t>((static_cast<uint16_t>(p[off]) << 8) | p[off + 1]);
    const size_t showerAvail = (n - 1) - (off + 2);
    if (showerLen == showerAvail) {
        out.showerClothInfo.assign(reinterpret_cast<const char*>(p + off + 2), showerLen);
    }
    out.loginState = p[n - 1];
    out.clothesRaw.assign(reinterpret_cast<const char*>(p + off - static_cast<size_t>(out.clothesCount) * 4), n - 1 - (off - static_cast<size_t>(out.clothesCount) * 4));
    out.rawBytes = payload;
    out.valid = true;
    return true;
}

// Panel-echo copy of a SEND_USERINFO payload with the nickname removed
// (nickLen = 0). The hidden legacy panel right-aligns "Lv.x <nick>" in a
// wide text field, so a long/wide nick is pushed left over the figure;
// the host snapshot/UI keeps the real nick untouched. Every other byte
// (pid/userID/level/color/profession/clothes/shower/loginState) is kept
// verbatim. Malformed input is returned unchanged.
inline std::string StripNickForPanelEcho(const std::string& rawBytes) {
    if (rawBytes.size() < 10) return rawBytes;
    const size_t nickLen = static_cast<uint8_t>(rawBytes[8]);
    if (9 + nickLen >= rawBytes.size()) return rawBytes;
    std::string out;
    out.reserve(rawBytes.size() - nickLen);
    out.append(rawBytes, 0, 8);
    out.push_back(char(0));
    out.append(rawBytes, 9 + nickLen, std::string::npos);
    return out;
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

struct HostAction {
    enum class Type { ChangeWindow, SwitchToNext, SwitchToLast, AddNewClient, CloseTarget };
    Type type = Type::ChangeWindow;
    uint32_t headerPid = 0;
    uint32_t targetPid = 0;  // first payload u32 when present, else headerPid
    std::string payload;
};

struct ClientSnapshot {
    uint32_t pid = 0;
    uint32_t userID = 0;
    std::string nick;
    uint32_t level = 0;
    int32_t profession = 0;
    int32_t color = -1;  // 24-bit RGB skin color, -1 = none (0xFFFFFFFF)
    uint32_t clothesCount = 0;
    std::vector<uint32_t> clothes;
    std::string showerClothInfo;
    uint32_t loginState = 0;
    bool loggedIn = false;
    int panelSlotIndex = -1;  // Res_MultiClientsPanel bar slot 0..9, -1 = unassigned
};

struct ServerSnapshot {
    bool listening = false;
    std::string ip = "127.0.0.1";
    uint16_t port = 0;
    std::string error;
    std::vector<ClientSnapshot> clients;
};

struct TriggerResult {
    int sent = 0;
    std::string message;
};

// On loopback there are two TCP table rows per connection: the server-side
// row (local == serverPort, remote == peerPort, owned by this host process)
// and the client-side row (local == peerPort, remote == serverPort, owned by
// the connecting runtime child). Only the client-side row identifies the peer.
inline bool IsClientTcpRow(uint16_t rowLocalPort, uint16_t rowRemotePort, uint16_t serverPort, uint16_t peerPort) {
    return rowLocalPort == peerPort && rowRemotePort == serverPort;
}

// Scans the TCP owner table for the client side of a loopback connection.
// Returns the owning PID, or 0 when no ESTAB client row matches.
inline uint32_t LookupPeerPidInTcpTable(uint16_t serverPort, uint16_t peerPort) {
    ULONG size = 0;
    uint32_t found = 0;
    if (GetExtendedTcpTable(nullptr, &size, FALSE, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) == ERROR_INSUFFICIENT_BUFFER && size > 0) {
        std::vector<uint8_t> buf(size);
        auto* table = reinterpret_cast<MIB_TCPTABLE_OWNER_PID*>(buf.data());
        if (GetExtendedTcpTable(table, &size, FALSE, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) == NO_ERROR) {
            for (DWORD i = 0; i < table->dwNumEntries; ++i) {
                const MIB_TCPROW_OWNER_PID& row = table->table[i];
                if (row.dwState != MIB_TCP_STATE_ESTAB) continue;
                if (IsClientTcpRow(ntohs(static_cast<u_short>(row.dwLocalPort)),
                                   ntohs(static_cast<u_short>(row.dwRemotePort)), serverPort, peerPort)) {
                    found = row.dwOwningPid;
                    break;
                }
            }
        }
    }
    return found;
}

class MultiClientsServer {
public:
    using HostActionCallback = std::function<void(const HostAction&)>;
    using StateChangedCallback = std::function<void()>;
    using TeamFormedCallback = std::function<void(int notifiedCount)>;

    HostActionCallback onHostAction;
    StateChangedCallback onStateChanged;
    TeamFormedCallback onTeamFormed;

    MultiClientsServer() = default;
    MultiClientsServer(const MultiClientsServer&) = delete;
    MultiClientsServer& operator=(const MultiClientsServer&) = delete;
    ~MultiClientsServer() { Stop(); }

    bool Start(const std::string& ip, uint16_t port, std::string& error) {
        std::lock_guard<std::mutex> lock(mutex_);
        if (running_) { error.clear(); return true; }
        error.clear();
        lastError_.clear();
        boundIp_ = SanitizeLoopbackIp(ip);
        if (!wsStarted_) {
            WSADATA wsa{};
            if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
                error = "WSAStartup failed";
                lastError_ = error;
                return false;
            }
            wsStarted_ = true;
        }
        SOCKET ls = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        if (ls == INVALID_SOCKET) { error = WinsockError("socket"); lastError_ = error; return false; }
        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_port = htons(port);
        inet_pton(AF_INET, boundIp_.c_str(), &addr.sin_addr);
        if (bind(ls, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) != 0) {
            error = WinsockError("bind");
            lastError_ = error;
            closesocket(ls);
            return false;
        }
        if (listen(ls, 16) != 0) {
            error = WinsockError("listen");
            lastError_ = error;
            closesocket(ls);
            return false;
        }
        sockaddr_in bound{};
        int blen = sizeof(bound);
        if (getsockname(ls, reinterpret_cast<sockaddr*>(&bound), &blen) == 0) boundPort_ = ntohs(bound.sin_port);
        else boundPort_ = port;
        listenSock_ = ls;
        running_ = true;
        thread_ = std::thread([this] { RunLoop(); });
        return true;
    }

    void Stop() {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (!running_ && listenSock_ == INVALID_SOCKET && thread_.joinable() == false) {
                if (wsStarted_) { WSACleanup(); wsStarted_ = false; }
                return;
            }
            running_ = false;
            if (listenSock_ != INVALID_SOCKET) { closesocket(listenSock_); listenSock_ = INVALID_SOCKET; }
            for (auto& c : clients_) closesocket(c->sock);
        }
        if (thread_.joinable()) thread_.join();
        {
            std::lock_guard<std::mutex> lock(mutex_);
            clients_.clear();
            actions_.clear();
            panelSlotPids_.clear();
            pendingLeaderPid_ = 0;
            if (wsStarted_) { WSACleanup(); wsStarted_ = false; }
            boundPort_ = 0;
        }
    }

    bool Listening() const {
        std::lock_guard<std::mutex> lock(mutex_);
        return running_ && listenSock_ != INVALID_SOCKET;
    }

    uint16_t BoundPort() const {
        std::lock_guard<std::mutex> lock(mutex_);
        return boundPort_;
    }

    void SetSyncOptions(bool syncCrystal, bool syncChangeCard) {
        std::lock_guard<std::mutex> lock(mutex_);
        syncCrystal_ = syncCrystal;
        syncChangeCard_ = syncChangeCard;
    }

    void SetUsersJsonPath(const std::filesystem::path& path) {
        usersStore_.SetPath(path);
    }

    ServerSnapshot GetSnapshot() const {
        std::lock_guard<std::mutex> lock(mutex_);
        ServerSnapshot s;
        s.listening = running_ && listenSock_ != INVALID_SOCKET;
        s.ip = boundIp_;
        s.port = boundPort_;
        s.error = lastError_;
        const std::vector<uint32_t> canonicalPids = CanonicalPanelPidsLocked();
        for (const auto& c : clients_) {
            ClientSnapshot cs;
            cs.pid = c->pid;
            const auto cit = std::find(canonicalPids.begin(), canonicalPids.end(), c->pid);
            cs.panelSlotIndex = cit == canonicalPids.end() ? -1 : static_cast<int>(cit - canonicalPids.begin());
            if (c->info.valid) {
                cs.userID = c->info.userID;
                cs.nick = c->info.nick;
                cs.level = c->info.level;
                cs.profession = c->info.profession;
                cs.color = c->info.color <= 0xFFFFFFu ? static_cast<int32_t>(c->info.color) : -1;
                cs.profession = std::clamp<int32_t>(c->info.profession, 0, 9);
                cs.clothesCount = c->info.clothesCount;
                cs.clothes = c->info.clothes;
                cs.showerClothInfo = c->info.showerClothInfo;
                cs.loginState = c->info.loginState;
                cs.loggedIn = c->info.userID != 0;
            }
            s.clients.push_back(std::move(cs));
        }
        return s;
    }

    std::vector<HostAction> DrainHostActions() {
        std::lock_guard<std::mutex> lock(mutex_);
        std::vector<HostAction> out;
        out.swap(actions_);
        return out;
    }

    TriggerResult TriggerFastEscape(uint32_t targetPid, bool allClients) {
        std::lock_guard<std::mutex> lock(mutex_);
        TriggerResult res;
        if (allClients) {
            for (const auto& c : clients_) {
                if (!c->info.valid || c->info.userID == 0) continue;
                std::string payload;
                AppendU32LE(payload, c->info.userID);
                if (SendLocked(c->sock, EncodePacket(c->pid, kCmdFastEscape, payload))) ++res.sent;
            }
            res.message = res.sent > 0
                ? "已向 " + std::to_string(res.sent) + " 个已登录窗口发送快速逃跑"
                : "没有已登录的窗口，无法快速逃跑";
            return res;
        }
        const Conn* target = FindByPidLocked(targetPid);
        if (!target || !target->info.valid || target->info.userID == 0) {
            res.message = "目标窗口未登录，无法快速逃跑";
            return res;
        }
        std::string payload;
        AppendU32LE(payload, target->info.userID);
        const std::string packet = EncodePacket(target->pid, kCmdFastEscape, payload);
        for (const auto& c : clients_) if (SendLocked(c->sock, packet)) ++res.sent;
        res.message = res.sent > 0 ? "快速逃跑指令已发送" : "快速逃跑发送失败";
        return res;
    }

    TriggerResult TriggerQuickTeam(uint32_t leaderPid) {
        std::lock_guard<std::mutex> lock(mutex_);
        TriggerResult res;
        Conn* leader = FindByPidLocked(leaderPid);
        if (!leader) {
            res.message = "未找到目标窗口，请先在游戏内打开多开通道";
            return res;
        }
        if (!leader->info.valid || leader->info.userID == 0) {
            res.message = "队长尚未登录，请先登录后再组队";
            return res;
        }
        pendingLeaderPid_ = leader->pid;
        if (SendLocked(leader->sock, EncodePacket(leader->pid, kCmdSignTeam, std::string{}))) res.sent = 1;
        int others = 0;
        for (const auto& c : clients_) {
            if (c->pid != leader->pid && c->info.valid && c->info.userID != 0) ++others;
        }
        res.message = others > 0
            ? "已通知队长建队，确认后将自动邀请 " + std::to_string(others) + " 名队员"
            : "已通知队长建队，当前无其他在线角色可邀请";
        return res;
    }

    void SetClientActiveState(uint32_t activePid, bool bgCpuSave) {
        std::lock_guard<std::mutex> lock(mutex_);
        if (bgCpuSave) {
            // Safety guard: never deactivate anything unless the active
            // client is actually connected and at least one other client
            // exists (prevents a black foreground screen on PID mismatch).
            bool hasActive = false;
            for (const auto& c : clients_) if (c->pid == activePid) hasActive = true;
            if (!hasActive || clients_.size() < 2) return;
            for (const auto& c : clients_) {
                const int16_t cmd = c->pid == activePid ? kCmdActivate : kCmdDeactivate;
                SendLocked(c->sock, EncodePacket(c->pid, cmd, std::string{}));
            }
            return;
        }
        for (const auto& c : clients_) SendLocked(c->sock, EncodePacket(c->pid, kCmdActivate, std::string{}));
    }

private:
    struct Conn {
        SOCKET sock = INVALID_SOCKET;
        uint32_t pid = 0;
        uint16_t peerPort = 0;
        std::string rx;
        ClientUserInfo info;
        bool panelPositioned = false;
    };

    static std::string WinsockError(const char* what) {
        return std::string(what) + " failed (Winsock " + std::to_string(WSAGetLastError()) + ")";
    }

    // Resolves the owning Windows PID of a loopback connection. Connections
    // owned by *this* process (unit tests) map to synthetic ids so several
    // test clients stay distinguishable.
    static uint32_t MapPeerPid(uint16_t serverPort, uint16_t peerPort) {
        static std::atomic<uint32_t> synthetic{1000001};
        const uint32_t selfPid = GetCurrentProcessId();
        const uint32_t found = LookupPeerPidInTcpTable(serverPort, peerPort);
        if (found == 0 || found == selfPid) return synthetic.fetch_add(1);
        return found;
    }

    bool SendLocked(SOCKET sock, const std::string& data) const {
        size_t sent = 0;
        while (sent < data.size()) {
            const int n = send(sock, data.data() + sent, static_cast<int>(data.size() - sent), 0);
            if (n <= 0) return false;
            sent += static_cast<size_t>(n);
        }
        return true;
    }

    Conn* FindByPidLocked(uint32_t pid) {
        for (auto& c : clients_) {
            if (c->pid == pid || (c->info.valid && c->info.pid == pid)) return c.get();
        }
        return nullptr;
    }

    void BroadcastLocked(const std::string& packet, const Conn* exclude) {
        for (const auto& c : clients_) {
            if (exclude && c.get() == exclude) continue;
            SendLocked(c->sock, packet);
        }
    }

    std::string UserInfoListPayloadLocked() const {
        // Wire format: optional uint8 record count prefix (AS3 readByte is
        // signed, so cap at 127), then each raw SEND_USERINFO payload.
        // Zero records -> empty payload (10-byte header only).
        std::vector<const std::string*> entries;
        for (const auto& c : clients_) {
            if (c->info.valid && !c->info.rawBytes.empty()) entries.push_back(&c->info.rawBytes);
        }
        if (entries.empty()) return std::string{};
        if (entries.size() > 127) entries.resize(127);
        std::string payload;
        payload.push_back(static_cast<char>(entries.size()));
        for (const std::string* e : entries) payload += StripNickForPanelEcho(*e);
        return payload;
    }

    void NotifyStateChanged() {
        if (onStateChanged) onStateChanged();
    }

    // Panel slots mirror Res_MultiClientsPanel bar order: first-seen pid
    // appends, disconnect erases and later slots shift down. mutex_ held.
    void EnsurePanelSlotLocked(uint32_t pid) {
        if (!pid) return;
        if (std::find(panelSlotPids_.begin(), panelSlotPids_.end(), pid) == panelSlotPids_.end())
            panelSlotPids_.push_back(pid);
    }

    int PanelSlotIndexLocked(uint32_t pid) const {
        const auto it = std::find(panelSlotPids_.begin(), panelSlotPids_.end(), pid);
        return it == panelSlotPids_.end() ? -1 : static_cast<int>(it - panelSlotPids_.begin());
    }
    // Global canonical bar order: every valid-info connection in clients_
    // order (capped at the 10 panel bars). After the 117 rearrange, every
    // window renders exactly this order as mc_bar[0..n), so a snapshot
    // panelSlotIndex is a true bar index in every window.
    std::vector<uint32_t> CanonicalPanelPidsLocked() const {
        std::vector<uint32_t> pids;
        for (const auto& c : clients_) {
            if (c->info.valid && pids.size() < 10) pids.push_back(c->pid);
        }
        return pids;
    }

    // kCmdRearrangeClientList (117): uint8 count + count x uint32 LE pid.
    std::string RearrangePayloadLocked() const {
        const std::vector<uint32_t> pids = CanonicalPanelPidsLocked();
        std::string payload;
        payload.push_back(static_cast<char>(pids.size()));
        for (uint32_t pid : pids) AppendU32LE(payload, pid);
        return payload;
    }

    void SendRearrangeLocked(Conn* only) {
        if (CanonicalPanelPidsLocked().empty()) return;
        if (only) {
            SendLocked(only->sock, EncodePacket(only->pid, kCmdRearrangeClientList, RearrangePayloadLocked()));
            return;
        }
        BroadcastLocked(EncodePacket(0, kCmdRearrangeClientList, RearrangePayloadLocked()), nullptr);
    }

    void SendPanelToRightOnceLocked(Conn* conn) {
        if (!conn || conn->panelPositioned) return;
        conn->panelPositioned = true;
        SendLocked(conn->sock, EncodePacket(conn->pid, kCmdSetPanelToRight, std::string{}));
    }
    // mutex_ must be held.
    void HandlePacketLocked(Conn* conn, const Packet& pkt) {
        EnsurePanelSlotLocked(conn->pid);
        switch (pkt.cmd) {
        case kCmdGetPid: {
            if (conn->pid >= 1000001) {
                const uint32_t realPid = MapPeerPid(boundPort_, conn->peerPort);
                if (realPid < 1000001 && realPid != conn->pid) {
                    const auto it = std::find(panelSlotPids_.begin(), panelSlotPids_.end(), conn->pid);
                    if (it != panelSlotPids_.end()) *it = realPid;
                    else panelSlotPids_.push_back(realPid);
                    conn->pid = realPid;
                }
            }
            std::string ver;
            AppendI32LE(ver, 2);
            SendLocked(conn->sock, EncodePacket(conn->pid, kCmdProtocolVersion, ver));
            SendLocked(conn->sock, EncodePacket(conn->pid, kCmdGetPid, std::string{}));
            break;
        }
        case kCmdGetUserInfoList:
            SendLocked(conn->sock, EncodePacket(conn->pid, kCmdGetUserInfoList, UserInfoListPayloadLocked()));
            SendRearrangeLocked(conn);
            SendPanelToRightOnceLocked(conn);
            break;
        case kCmdSendUserInfo: {
            ClientUserInfo info;
            if (ParseSendUserInfo(pkt.payload, info)) {
                conn->info = std::move(info);
            }
            BroadcastLocked(EncodePacket(conn->pid, kCmdGetUserInfoList, UserInfoListPayloadLocked()), nullptr);
            SendRearrangeLocked(nullptr);
            NotifyStateChanged();
            break;
        }
        case kCmdSignTeam: {
            uint32_t leaderUserID = conn->info.valid ? conn->info.userID : 0;
            if (leaderUserID == 0 && pkt.payload.size() >= 4) {
                leaderUserID = ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data()));
            }
            if (pendingLeaderPid_ != 0 && pendingLeaderPid_ == conn->pid) {
                pendingLeaderPid_ = 0;
                std::string payload;
                AppendU32LE(payload, leaderUserID);
                const std::string packet = EncodePacket(conn->pid, kCmdJoinTeam, payload);
                int notified = 0;
                for (const auto& c : clients_) {
                    if (c.get() == conn) continue;
                    if (!c->info.valid || c->info.userID == 0) continue;
                    if (SendLocked(c->sock, packet)) ++notified;
                }
                if (onTeamFormed) onTeamFormed(notified);
            }
            break;
        }
        case kCmdTeamChangeAttr:
            if (syncCrystal_) BroadcastLocked(EncodePacket(conn->pid, pkt.cmd, pkt.payload), conn);
            break;
        case kCmdTeamUseChangeCard:
            if (syncChangeCard_) BroadcastLocked(EncodePacket(conn->pid, pkt.cmd, pkt.payload), conn);
            break;
        case kCmdRearrangeClientList:
            BroadcastLocked(EncodePacket(conn->pid, pkt.cmd, pkt.payload), conn);
            break;
        case kCmdChangeClientWindow:
        case kCmdSwitchToNext:
        case kCmdSwitchToLast:
        case kCmdAddNewClient:
        case kCmdCloseTargetClient: {
            HostAction a;
            a.headerPid = pkt.pid;
            a.targetPid = pkt.pid;
            if (pkt.payload.size() >= 4) a.targetPid = ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data()));
            a.payload = pkt.payload;
            switch (pkt.cmd) {
            case kCmdChangeClientWindow: a.type = HostAction::Type::ChangeWindow; break;
            case kCmdSwitchToNext: a.type = HostAction::Type::SwitchToNext; break;
            case kCmdSwitchToLast: a.type = HostAction::Type::SwitchToLast; break;
            case kCmdAddNewClient: a.type = HostAction::Type::AddNewClient; break;
            default: a.type = HostAction::Type::CloseTarget; break;
            }
            actions_.push_back(a);
            if (onHostAction) onHostAction(a);
            break;
        }
        case 126: {
            if (pkt.payload.size() >= 4) {
                const uint32_t len = ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data()));
                if (4ull + len <= pkt.payload.size())
                    usersStore_.SaveUsersJson(pkt.payload.substr(4, len));
            }
            break;
        }
        case 127: {
            // GET_FLASH_SHAREDOBJECTS: AS3 reads uint32 length then UTF bytes;
            // a bare "[]" would EOFError and silently stall the login flow.
            const std::string json = usersStore_.GetUsersJson();
            std::string payload;
            AppendU32LE(payload, static_cast<uint32_t>(json.size()));
            payload += json;
            SendLocked(conn->sock, EncodePacket(conn->pid, pkt.cmd, payload));
            break;
        }
        case 128: {
            if (pkt.payload.size() >= 4) {
                const uint32_t len = ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data()));
                if (4ull + len <= pkt.payload.size())
                    usersStore_.UpsertSingleUserJson(pkt.payload.substr(4, len));
            }
            break;
        }
        case 129: {
            if (pkt.payload.size() >= 4)
                usersStore_.RemoveSingleUser(ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data())));
            break;
        }
        default:
            break;  // unknown commands are safely ignored
        }
    }

    void CloseConnLocked(Conn* conn) {
        const uint32_t pid = conn->pid;
        if (conn->sock != INVALID_SOCKET) closesocket(conn->sock);
        clients_.erase(std::remove_if(clients_.begin(), clients_.end(),
                                        [&](const std::unique_ptr<Conn>& c) { return c.get() == conn; }),
                       clients_.end());
        const auto slotIt = std::find(panelSlotPids_.begin(), panelSlotPids_.end(), pid);
        if (slotIt != panelSlotPids_.end()) panelSlotPids_.erase(slotIt);
        if (pendingLeaderPid_ == pid) pendingLeaderPid_ = 0;
        std::string payload;
        AppendU32LE(payload, pid);
        BroadcastLocked(EncodePacket(pid, kCmdRemoveClosedClient, payload), nullptr);
        SendRearrangeLocked(nullptr);
        NotifyStateChanged();
    }

    void RunLoop() {
        std::vector<char> buf(65536);
        while (true) {
            SOCKET listenSock = INVALID_SOCKET;
            std::vector<SOCKET> socks;
            {
                std::lock_guard<std::mutex> lock(mutex_);
                if (!running_) break;
                listenSock = listenSock_;
                for (const auto& c : clients_) socks.push_back(c->sock);
            }
            fd_set rfds;
            FD_ZERO(&rfds);
            if (listenSock != INVALID_SOCKET) FD_SET(listenSock, &rfds);
            for (SOCKET s : socks) FD_SET(s, &rfds);
            timeval tv{0, 200000};
            const int ready = select(0, &rfds, nullptr, nullptr, &tv);
            if (ready < 0) {
                std::lock_guard<std::mutex> lock(mutex_);
                if (!running_) break;
                continue;
            }
            if (ready == 0) continue;
            std::lock_guard<std::mutex> lock(mutex_);
            if (!running_) break;
            if (listenSock != INVALID_SOCKET && FD_ISSET(listenSock, &rfds)) {
                sockaddr_in peer{};
                int plen = sizeof(peer);
                SOCKET cs = accept(listenSock_, reinterpret_cast<sockaddr*>(&peer), &plen);
                if (cs != INVALID_SOCKET && clients_.size() >= 32) { closesocket(cs); cs = INVALID_SOCKET; }
                if (cs != INVALID_SOCKET) {
                    const DWORD timeoutMs = 2000;
                    setsockopt(cs, SOL_SOCKET, SO_SNDTIMEO, reinterpret_cast<const char*>(&timeoutMs), sizeof(timeoutMs));
                    auto conn = std::make_unique<Conn>();
                    conn->sock = cs;
                    conn->pid = MapPeerPid(boundPort_, ntohs(peer.sin_port));
                    conn->peerPort = ntohs(peer.sin_port);
                    clients_.push_back(std::move(conn));
                    NotifyStateChanged();
                }
            }
            // Same-thread recv/process pass over readable client sockets.
            std::vector<Conn*> dead;
            for (const auto& c : clients_) {
                if (!FD_ISSET(c->sock, &rfds)) continue;
                const int n = recv(c->sock, buf.data(), static_cast<int>(buf.size()), 0);
                if (n <= 0) { dead.push_back(c.get()); continue; }
                c->rx.append(buf.data(), static_cast<size_t>(n));
                bool drop = false;
                while (true) {
                    Packet pkt;
                    size_t used = 0;
                    const ParseResult pr = TryParsePacket(reinterpret_cast<const uint8_t*>(c->rx.data()), c->rx.size(), pkt, used);
                    if (pr == ParseResult::NeedMore) break;
                    if (pr == ParseResult::Invalid) { drop = true; break; }
                    c->rx.erase(0, used);
                    HandlePacketLocked(c.get(), pkt);
                    if (!running_) break;
                }
                if (drop || c->rx.size() > kMaxPacketSize) dead.push_back(c.get());
            }
            for (Conn* d : dead) CloseConnLocked(d);
        }
    }

    mutable std::mutex mutex_;
    std::vector<std::unique_ptr<Conn>> clients_;
    std::vector<uint32_t> panelSlotPids_;
    shell_users::UsersJsonStore usersStore_;
    std::vector<HostAction> actions_;
    SOCKET listenSock_ = INVALID_SOCKET;
    std::thread thread_;
    bool running_ = false;
    bool wsStarted_ = false;
    bool syncCrystal_ = true;
    bool syncChangeCard_ = true;
    uint32_t pendingLeaderPid_ = 0;
    uint16_t boundPort_ = 0;
    std::string boundIp_ = "127.0.0.1";
    std::string lastError_;
};

}  // namespace shell_multiclients
