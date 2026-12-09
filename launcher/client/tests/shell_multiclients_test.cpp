#include "../shell_multiclients.h"
#include "../shell_avatar.h"
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>

#include <filesystem>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

namespace fs = std::filesystem;
using namespace shell_multiclients;

static int g_fail = 0;
static int g_pass = 0;
#define CHECK(cond, name) do { if (cond) { ++g_pass; std::cout << "PASS " << name << "\n"; } else { ++g_fail; std::cout << "FAIL " << name << "\n"; } } while (0)

static std::string UserInfoPayload(uint32_t pid, uint32_t userID, const std::string& nick, uint32_t level, int16_t prof, uint32_t color, uint8_t loginState, const std::string& shower = "1001,1002") {
    std::string p;
    AppendI32LE(p, static_cast<int32_t>(pid));
    AppendU32LE(p, userID);
    p.push_back(static_cast<char>(nick.size()));
    p += nick;
    p.push_back(static_cast<char>(level));
    AppendU32LE(p, color);
    AppendI16LE(p, prof);
    p.push_back(static_cast<char>(2));          // clothesCount
    p += "\x01\x02\x03\x04\x05\x06\x07\x08";  // clothes[0..1] as uint32 LE
    p.push_back(static_cast<char>((shower.size() >> 8) & 0xFF));  // AS3 writeUTF length (BE uint16)
    p.push_back(static_cast<char>(shower.size() & 0xFF));
    p += shower;
    p.push_back(static_cast<char>(loginState));
    return p;
}

struct TestClient {
    SOCKET sock = INVALID_SOCKET;
    std::string rx;
    uint32_t mappedPid = 0;

    bool Connect(uint16_t port) {
        sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        if (sock == INVALID_SOCKET) return false;
        const DWORD tmo = 3000;
        setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char*>(&tmo), sizeof(tmo));
        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_port = htons(port);
        inet_pton(AF_INET, "127.0.0.1", &addr.sin_addr);
        return connect(sock, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) == 0;
    }
    void Close() { if (sock != INVALID_SOCKET) { closesocket(sock); sock = INVALID_SOCKET; } }
    bool SendPacket(uint32_t pid, int16_t cmd, const std::string& payload) {
        const std::string data = EncodePacket(pid, cmd, payload);
        size_t off = 0;
        while (off < data.size()) {
            const int n = send(sock, data.data() + off, static_cast<int>(data.size() - off), 0);
            if (n <= 0) return false;
            off += static_cast<size_t>(n);
        }
        return true;
    }
    bool RecvPacket(Packet& out, DWORD timeoutMs = 3000) {
        const DWORD tmo = timeoutMs;
        setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char*>(&tmo), sizeof(tmo));
        std::vector<char> buf(65536);
        while (true) {
            size_t used = 0;
            const ParseResult pr = TryParsePacket(reinterpret_cast<const uint8_t*>(rx.data()), rx.size(), out, used);
            if (pr == ParseResult::Ok) { std::cout << "  [diag] recv cmd=" << out.cmd << " pid=" << out.pid << " len=" << out.payload.size() << "\n"; rx.erase(0, used); return true; }
            if (pr == ParseResult::Invalid) return false;
            const int n = recv(sock, buf.data(), static_cast<int>(buf.size()), 0);
            if (n <= 0) return false;
            rx.append(buf.data(), static_cast<size_t>(n));
        }
    }
    // Server-thread replies and test-thread Trigger broadcasts can race, so
    // wait for a specific command, discarding unrelated packets.
    bool RecvUntil(Packet& out, int16_t cmd, DWORD totalMs = 3000) {
        const ULONGLONG deadline = GetTickCount64() + totalMs;
        while (GetTickCount64() < deadline) {
            if (RecvPacket(out, 500)) {
                if (out.cmd == cmd) return true;
                std::cout << "  [diag] discarded cmd=" << out.cmd << " while awaiting " << cmd << "\n";
                continue;
            }
        }
        return false;
    }
};

int main() {
    WSADATA wsa{};
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) { std::cout << "FAIL WSAStartup\n"; return 1; }

    // --- codec ---
    {
        const std::string wire = EncodePacket(12345, kCmdGetPid, "");
        CHECK(wire.size() == 10, "encode empty packet is 10 bytes");
        Packet p; size_t used = 0;
        CHECK(TryParsePacket(reinterpret_cast<const uint8_t*>(wire.data()), wire.size(), p, used) == ParseResult::Ok &&
              p.pid == 12345 && p.cmd == kCmdGetPid && p.payload.empty() && used == 10, "codec roundtrip empty");
        const std::string wire2 = EncodePacket(7, kCmdSendUserInfo, "hello");
        CHECK(TryParsePacket(reinterpret_cast<const uint8_t*>(wire2.data()), 6, p, used) == ParseResult::NeedMore, "split packet NeedMore");
        CHECK(TryParsePacket(reinterpret_cast<const uint8_t*>(wire2.data()), wire2.size(), p, used) == ParseResult::Ok && p.payload == "hello", "codec payload");
        std::string bad;
        AppendU32LE(bad, 5); bad += "0123456789";
        CHECK(TryParsePacket(reinterpret_cast<const uint8_t*>(bad.data()), bad.size(), p, used) == ParseResult::Invalid, "totalLen < 10 Invalid");
        std::string huge;
        AppendU32LE(huge, 2000000); huge += "0123456789";
        CHECK(TryParsePacket(reinterpret_cast<const uint8_t*>(huge.data()), huge.size(), p, used) == ParseResult::Invalid, "totalLen > max Invalid");
        // glued packets
        const std::string glued = wire + wire2;
        size_t u1 = 0, u2 = 0; Packet p1, p2;
        CHECK(TryParsePacket(reinterpret_cast<const uint8_t*>(glued.data()), glued.size(), p1, u1) == ParseResult::Ok &&
              TryParsePacket(reinterpret_cast<const uint8_t*>(glued.data()) + u1, glued.size() - u1, p2, u2) == ParseResult::Ok &&
              p1.cmd == kCmdGetPid && p2.cmd == kCmdSendUserInfo, "glued packets parse sequentially");
    }

    // --- SEND_USERINFO parse ---
    {
        const std::string nick = "\xE6\x91\xA9\xE5\xB0\x94\xE9\xAA\x91\xE5\xA3\xAB";  // UTF-8 nickname bytes
        const std::string payload = UserInfoPayload(777, 4242, nick, 88, 3, 0x11223344, 1);
        ClientUserInfo info;
        CHECK(ParseSendUserInfo(payload, info) && info.pid == 777 && info.userID == 4242 && info.nick == nick &&
              info.level == 88 && info.profession == 3 && info.color == 0x11223344 && info.clothesCount == 2 &&
              info.clothes.size() == 2 && info.clothes[0] == 0x04030201u && info.clothes[1] == 0x08070605u &&
              info.showerClothInfo == "1001,1002" &&
              info.loginState == 1 && info.rawBytes == payload, "SEND_USERINFO parse utf8/clothes/tail");
        std::string corrupt = payload;
        const size_t showerLenPos = corrupt.size() - 1 - std::string("1001,1002").size() - 2;
        corrupt[showerLenPos] = static_cast<char>(0xFF);
        corrupt[showerLenPos + 1] = static_cast<char>(0xFF);
        ClientUserInfo corruptInfo;
        CHECK(ParseSendUserInfo(corrupt, corruptInfo) && corruptInfo.valid && corruptInfo.clothes.size() == 2 &&
              corruptInfo.showerClothInfo.empty() && corruptInfo.loginState == 1,
              "SEND_USERINFO shower length mismatch keeps empty not rejected");
        const std::string emptyShowerPayload = UserInfoPayload(778, 4243, nick, 88, 3, 0x11223344, 1, "");
        ClientUserInfo emptyInfo;
        CHECK(ParseSendUserInfo(emptyShowerPayload, emptyInfo) && emptyInfo.showerClothInfo.empty() && emptyInfo.clothes.size() == 2,
              "SEND_USERINFO empty showerClothInfo parses");
        std::string trunc = payload.substr(0, 10);
        ClientUserInfo badInfo;
        CHECK(!ParseSendUserInfo(trunc, badInfo), "SEND_USERINFO truncated rejected");
        ClientUserInfo shortInfo;
        CHECK(!ParseSendUserInfo(payload.substr(0, payload.size() - 15), shortInfo), "SEND_USERINFO truncated clothes rejected");
    }

    // --- config parse ---
    {
        const fs::path dir = fs::temp_directory_path() / "mh-multiclients-test";
        std::error_code ec;
        fs::remove_all(dir, ec);
        fs::create_directories(dir / "version", ec);
        const LocalSocketConfig missing = ReadLocalSocketConfig(dir);
        CHECK(missing.ip == "127.0.0.1" && missing.port == 8888, "config missing file defaults");
        {
            std::ofstream out(dir / "version" / "config.txt", std::ios::binary);
            out << "LocalSocketServerIp=8.8.8.8\r\nLocalSocketServerPort=9999\r\n";
        }
        const LocalSocketConfig c1 = ReadLocalSocketConfig(dir);
        CHECK(c1.ip == "127.0.0.1" && c1.port == 9999, "config non-loopback ip sanitized, port kept");
        {
            std::ofstream out(dir / "version" / "config.txt", std::ios::binary | std::ios::trunc);
            out << "LocalSocketServerIp=127.0.0.2\nLocalSocketServerPort=abc\n";
        }
        const LocalSocketConfig c2 = ReadLocalSocketConfig(dir);
        CHECK(c2.ip == "127.0.0.2" && c2.port == 8888, "config loopback ip kept, bad port defaults");
        fs::remove_all(dir, ec);
    }

    // --- server integration on OS-assigned port ---
    {
        MultiClientsServer server;
        int teamFormedCount = -1;
        server.onTeamFormed = [&](int n) { teamFormedCount = n; };
        std::string err;
        CHECK(server.Start("127.0.0.1", 0, err), "server starts on port 0");
        const uint16_t port = server.BoundPort();
        CHECK(port != 0, "BoundPort reports assigned port");

        TestClient a, b;
        CHECK(a.Connect(port), "client A connects");
        Packet pkt;
        CHECK(a.SendPacket(0, kCmdGetPid, "") && a.RecvPacket(pkt) && pkt.cmd == kCmdProtocolVersion &&
              pkt.payload.size() == 4 && ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data())) == 2,
              "GET_PID first replies PROTOCOL_VERSION(2)");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdGetPid, "GET_PID second replies GET_PID");
        a.mappedPid = pkt.pid;
        CHECK(a.mappedPid != 0, "client A mapped pid nonzero");
        {
            sockaddr_in localAddr{};
            int llen = sizeof(localAddr);
            const uint16_t peerPortA = getsockname(a.sock, reinterpret_cast<sockaddr*>(&localAddr), &llen) == 0 ? ntohs(localAddr.sin_port) : 0;
            CHECK(peerPortA != 0 && peerPortA != port, "client A local peer port distinct from server port");
            CHECK(IsClientTcpRow(peerPortA, port, port, peerPortA), "IsClientTcpRow matches client-side row");
            CHECK(!IsClientTcpRow(port, peerPortA, port, peerPortA), "IsClientTcpRow rejects server-side row");
            CHECK(LookupPeerPidInTcpTable(port, peerPortA) == GetCurrentProcessId(), "LookupPeerPidInTcpTable finds client-side owner pid");
        }

        CHECK(a.SendPacket(a.mappedPid, kCmdGetUserInfoList, "") && a.RecvPacket(pkt) && pkt.cmd == kCmdGetUserInfoList && pkt.payload.empty(), "GET_USERINFO_LIST empty payload when no users");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdSetPanelToRight && pkt.payload.empty(), "101 reply then SET_PANEL_TO_RIGHT(119) pure header");

        const std::string infoA = UserInfoPayload(a.mappedPid, 1001, "Alpha", 50, 1, 0xAABBCCDD, 1);
        const std::string echoA = StripNickForPanelEcho(infoA);
        CHECK(echoA.size() + 5 == infoA.size() && static_cast<uint8_t>(echoA[8]) == 0 && echoA.compare(0, 8, infoA, 0, 8) == 0 && echoA.compare(9, std::string::npos, infoA, 14, std::string::npos) == 0, "StripNickForPanelEcho zeroes nickLen, tail bytes verbatim");
        CHECK(a.SendPacket(a.mappedPid, kCmdSendUserInfo, infoA), "A sends SEND_USERINFO");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdGetUserInfoList && pkt.payload.size() == echoA.size() + 1 && static_cast<uint8_t>(pkt.payload[0]) == 1 && pkt.payload.compare(1, std::string::npos, echoA) == 0 && static_cast<uint8_t>(pkt.payload[9]) == 0, "A receives broadcast userinfo list with count prefix 1");

        CHECK(b.Connect(port), "client B connects");
        CHECK(b.SendPacket(0, kCmdGetPid, "") && b.RecvPacket(pkt) && b.RecvPacket(pkt) && pkt.cmd == kCmdGetPid, "B handshake");
        b.mappedPid = pkt.pid;
        CHECK(b.mappedPid != a.mappedPid, "client B mapped pid distinct");
        const std::string infoB = UserInfoPayload(b.mappedPid, 1002, "Beta", 60, 2, 0x11223344, 1);
        const std::string echoB = StripNickForPanelEcho(infoB);
        CHECK(b.SendPacket(b.mappedPid, kCmdSendUserInfo, infoB), "B sends SEND_USERINFO");
        CHECK(b.RecvPacket(pkt) && pkt.cmd == kCmdGetUserInfoList && pkt.payload.size() == echoA.size() + echoB.size() + 1 && static_cast<uint8_t>(pkt.payload[0]) == 2 && pkt.payload.compare(1, std::string::npos, echoA + echoB) == 0 && static_cast<uint8_t>(pkt.payload[9]) == 0 && static_cast<uint8_t>(pkt.payload[9 + echoA.size()]) == 0, "B receives full userinfo list with count prefix 2");
        CHECK(b.RecvPacket(pkt) && pkt.cmd == kCmdRearrangeClientList && pkt.payload.size() == 9 && static_cast<uint8_t>(pkt.payload[0]) == 2 && ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data() + 1)) == a.mappedPid && ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data() + 5)) == b.mappedPid, "B receives REARRANGE(117) canonical pid order");
        {
            const ServerSnapshot midSnap = server.GetSnapshot();
            int slotA = -1, slotB = -1;
            std::string nickA, nickB;
            for (const auto& c : midSnap.clients) {
                if (c.userID == 1001) { slotA = c.panelSlotIndex; nickA = c.nick; }
                if (c.userID == 1002) { slotB = c.panelSlotIndex; nickB = c.nick; }
            }
            CHECK(slotA == 0 && slotB == 1, "panelSlotIndex assigned in first-seen order");
            CHECK(nickA == "Alpha" && nickB == "Beta", "snapshot keeps real nicknames for host UI");
        }

        CHECK(a.SendPacket(a.mappedPid, kCmdGetUserInfoList, ""), "A requests userinfo list");
        CHECK(a.RecvUntil(pkt, kCmdRearrangeClientList) && pkt.payload.size() == 5 && static_cast<uint8_t>(pkt.payload[0]) == 1 && ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data() + 1)) == a.mappedPid, "A drains pending REARRANGE(117) from 102 broadcast");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdGetUserInfoList && pkt.payload.size() == echoA.size() + echoB.size() + 1 && static_cast<uint8_t>(pkt.payload[0]) == 2 && pkt.payload.compare(1, std::string::npos, echoA + echoB) == 0 && static_cast<uint8_t>(pkt.payload[9]) == 0, "GET_USERINFO_LIST returns count-prefixed nick-stripped concat");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdRearrangeClientList && pkt.payload.size() == 9, "A receives REARRANGE(117) after 101 broadcast");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdGetUserInfoList, "A receives 101 reply");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdRearrangeClientList && pkt.payload.size() == 9 && ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data() + 1)) == a.mappedPid && ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data() + 5)) == b.mappedPid, "A receives REARRANGE(117) after 101 reply");

        CHECK(a.SendPacket(a.mappedPid, 127, "") && a.RecvUntil(pkt, 127) && pkt.payload.size() == 6 &&
              ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data())) == 2 && pkt.payload.compare(4, 2, "[]") == 0,
              "GET_FLASH_SHAREDOBJECTS 127 replies uint32-length-prefixed []");

        const TriggerResult esc = server.TriggerFastEscape(a.mappedPid, false);
        CHECK(esc.sent == 2, "TriggerFastEscape broadcast sent=2");
        CHECK(a.RecvUntil(pkt, kCmdFastEscape) && pkt.payload.size() == 4 &&
              ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data())) == 1001, "A receives FAST_ESCAPE userID");
        CHECK(b.RecvUntil(pkt, kCmdFastEscape), "B receives FAST_ESCAPE");

        const TriggerResult team = server.TriggerQuickTeam(a.mappedPid);
        CHECK(team.sent == 1, "TriggerQuickTeam sends SIGN_TEAM");
        CHECK(a.RecvUntil(pkt, kCmdSignTeam), "leader receives SIGN_TEAM");
        CHECK(a.SendPacket(a.mappedPid, kCmdSignTeam, ""), "leader confirms SIGN_TEAM");
        CHECK(b.RecvUntil(pkt, kCmdJoinTeam) && pkt.payload.size() == 4 &&
              ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data())) == 1001, "B receives JOIN_TEAM leaderUserID");
        CHECK(teamFormedCount == 1, "onTeamFormed notified count = 1");

        server.SetSyncOptions(false, true);
        CHECK(a.SendPacket(a.mappedPid, kCmdTeamChangeAttr, "crystal"), "A sends TEAM_CHANGE_ATTR (sync off)");
        CHECK(!b.RecvPacket(pkt, 400), "TEAM_CHANGE_ATTR blocked when syncCrystal off");
        server.SetSyncOptions(true, false);
        CHECK(a.SendPacket(a.mappedPid, kCmdTeamChangeAttr, "crystal"), "A sends TEAM_CHANGE_ATTR (sync on)");
        CHECK(b.RecvUntil(pkt, kCmdTeamChangeAttr) && pkt.payload == "crystal", "TEAM_CHANGE_ATTR forwarded when on");
        CHECK(a.SendPacket(a.mappedPid, kCmdTeamUseChangeCard, "card"), "A sends TEAM_USE_CHANGE_CARD (sync off)");
        CHECK(!b.RecvPacket(pkt, 400), "TEAM_USE_CHANGE_CARD blocked when syncChangeCard off");
        server.SetSyncOptions(true, true);
        CHECK(b.SendPacket(b.mappedPid, kCmdTeamUseChangeCard, "card2"), "B sends TEAM_USE_CHANGE_CARD (sync on)");
        CHECK(a.RecvUntil(pkt, kCmdTeamUseChangeCard) && pkt.payload == "card2", "TEAM_USE_CHANGE_CARD forwarded when on");

        server.SetClientActiveState(b.mappedPid, true);
        CHECK(a.RecvUntil(pkt, kCmdDeactivate), "A receives DEACTIVATE");
        CHECK(b.RecvUntil(pkt, kCmdActivate), "B receives ACTIVATE");
        server.SetClientActiveState(b.mappedPid, false);
        CHECK(a.RecvUntil(pkt, kCmdActivate), "A receives ACTIVATE on restore");
        CHECK(b.RecvUntil(pkt, kCmdActivate), "B receives ACTIVATE on restore");

        b.Close();
        CHECK(a.RecvUntil(pkt, kCmdRemoveClosedClient) && pkt.payload.size() == 4 &&
              ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data())) == b.mappedPid, "A receives REMOVE_CLOSED_CLIENT");
        CHECK(a.RecvPacket(pkt) && pkt.cmd == kCmdRearrangeClientList && pkt.payload.size() == 5 && static_cast<uint8_t>(pkt.payload[0]) == 1 && ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data() + 1)) == a.mappedPid, "A receives REARRANGE(117) after disconnect");

        const ServerSnapshot snap = server.GetSnapshot();
        CHECK(snap.listening && snap.port == port, "snapshot listening+port");
        bool snapClothesOk = false;
        for (const auto& c : snap.clients) if (c.userID == 1001) snapClothesOk = c.clothes.size() == 2 && c.clothes[0] == 0x04030201u && c.clothes[1] == 0x08070605u && c.showerClothInfo == "1001,1002" && c.clothesCount == 2 && c.panelSlotIndex == 0;
        CHECK(snapClothesOk, "snapshot carries clothes[]/showerClothInfo and slots repack on disconnect");
        a.Close();
        server.Stop();
        CHECK(!server.Listening(), "server stopped");
    }

    // --- shell_avatar strip processing ---
    {
        constexpr uint32_t SW = 194, SH = 560;
        std::vector<uint8_t> strip(static_cast<size_t>(SW) * SH * 4, 0);
        auto setPx = [&](int x, int y, uint8_t r, uint8_t g, uint8_t b) {
            if (x < 0 || y < 0 || x >= static_cast<int>(SW) || y >= static_cast<int>(SH)) return;
            uint8_t* p = &strip[(static_cast<size_t>(y) * SW + static_cast<size_t>(x)) * 4];
            p[0] = r; p[1] = g; p[2] = b; p[3] = 255;
        };
        auto fillRect = [&](int x0, int y0, int x1, int y1, uint8_t r, uint8_t g, uint8_t b) {
            for (int y = y0; y <= y1; ++y) for (int x = x0; x <= x1; ++x) setPx(x, y, r, g, b);
        };
        auto borderRect = [&](int x0, int y0, int x1, int y1, int t, uint8_t r, uint8_t g, uint8_t b) {
            fillRect(x0, y0, x1, y0 + t - 1, r, g, b);
            fillRect(x0, y1 - t + 1, x1, y1, r, g, b);
            fillRect(x0, y0, x0 + t - 1, y1, r, g, b);
            fillRect(x1 - t + 1, y0, x1, y1, r, g, b);
        };
        fillRect(0, 0, 193, 559, 214, 175, 124);  // parchment
        borderRect(2, 4, 191, 66, 3, 130, 255, 127);   // bright green outer frame
        borderRect(6, 7, 187, 63, 3, 148, 94, 49);     // brown inner frame (flush under green)
        fillRect(30, 7, 42, 8, 130, 255, 127);         // green remnant inside crop top
        for (int i = 0; i < 7; ++i) {                  // AA arc remnant, top-left
            setPx(9 + i * 2, 12 - i, 180, 135, 90);
            setPx(10 + i * 2, 12 - i, 180, 135, 90);
            setPx(9 + i * 2, 13 - i, 180, 135, 90);
        }
        fillRect(58, 7, 67, 10, 60, 60, 60);           // right-edge text remnant
        fillRect(24, 12, 62, 52, 20, 16, 14);          // black mole outline
        fillRect(26, 14, 60, 50, 150, 105, 70);        // skin face
        fillRect(30, 16, 56, 26, 40, 90, 200);         // blue helmet
        fillRect(40, 32, 47, 37, 222, 75, 53);         // red nose
        fillRect(10, 18, 10, 45, 96, 58, 32);          // crop x=2 vertical brown line, 28px
        fillRect(44, 10, 46, 11, 90, 180, 90);         // hat-top green speck, crop top rows
        fillRect(115, 20, 125, 28, 220, 190, 60);       // right text-zone block (x_rel>=96)
        fillRect(32, 50, 53, 63, 96, 64, 44);          // torso exiting bottom edge
        fillRect(38, 57, 47, 63, 150, 96, 52);         // brown collar at bottom centre
        fillRect(32, 15, 54, 17, 110, 70, 38);         // dark-brown hat shadow
        uint32_t outW = 0, outH = 0;
        std::vector<uint8_t> bgra;
        const bool ok = shell_avatar::ProcessBarAvatarRgba(strip.data(), SW, SH, 0, 1, outW, outH, bgra);
        CHECK(ok, "avatar strip processing succeeds");
        CHECK(outW > 0 && outH > 0 && bgra.size() == static_cast<size_t>(outW) * outH * 4, "avatar tight size consistent");
        auto countColor = [&](uint8_t b, uint8_t g, uint8_t r) {
            size_t n = 0;
            for (size_t i = 0; i + 3 < bgra.size(); i += 4) if (bgra[i + 3] > 0 && bgra[i] == b && bgra[i + 1] == g && bgra[i + 2] == r) ++n;
            return n;
        };
        CHECK(countColor(127, 255, 130) == 0, "avatar green frame removed");
        CHECK(countColor(49, 94, 148) == 0, "avatar brown frame removed");
        CHECK(countColor(90, 135, 180) == 0, "avatar AA arc remnant removed");
        CHECK(countColor(60, 60, 60) == 0, "avatar right text remnant removed");
        CHECK(countColor(70, 105, 150) > 0, "avatar skin face kept");
        CHECK(countColor(53, 75, 222) > 0, "avatar red nose kept");
        CHECK(countColor(200, 90, 40) > 0, "avatar blue helmet kept (no blue culling)");
        CHECK(countColor(52, 96, 150) == 30, "avatar bottom collar fully kept (no bottom flood)");
        CHECK(countColor(38, 70, 110) == 69, "avatar hat shadow kept (no brown threshold bleed)");
        CHECK(countColor(32, 58, 96) == 0, "avatar left vertical brown line removed (largest-only)");
        CHECK(countColor(90, 180, 90) == 0, "avatar hat-top green speck removed");
        CHECK(countColor(60, 190, 220) == 0, "avatar right text-zone block excluded");
        CHECK(outW <= 48, "avatar tight crop excludes left line");
        bool anyTransparent = false;
        for (size_t i = 3; i < bgra.size(); i += 4) if (bgra[i] == 0) { anyTransparent = true; break; }
        CHECK(anyTransparent, "avatar background transparent");
        {
            // Last-bar bottom frame protection (slot 2): parchment panel
            // backdrop below the bar must not widen innerB past +53.
            borderRect(2, 118, 191, 170, 3, 130, 255, 127);
            borderRect(6, 121, 187, 167, 3, 148, 94, 49);
            fillRect(24, 128, 62, 166, 20, 16, 14);
            fillRect(26, 130, 60, 164, 150, 105, 70);
            fillRect(30, 132, 56, 142, 40, 90, 200);
            fillRect(40, 148, 47, 153, 222, 75, 53);
            fillRect(32, 158, 53, 166, 96, 64, 44);
            fillRect(38, 160, 47, 166, 150, 96, 52);
            uint32_t outW2 = 0, outH2 = 0;
            std::vector<uint8_t> bgra2;
            const bool ok2 = shell_avatar::ProcessBarAvatarRgba(strip.data(), SW, SH, 2, 3, outW2, outH2, bgra2);
            auto countColor2 = [&](uint8_t b, uint8_t g, uint8_t r) {
                size_t n = 0;
                for (size_t i = 0; i + 3 < bgra2.size(); i += 4) if (bgra2[i + 3] > 0 && bgra2[i] == b && bgra2[i + 1] == g && bgra2[i + 2] == r) ++n;
                return n;
            };
            CHECK(ok2, "avatar last bar processing succeeds");
            CHECK(countColor2(49, 94, 148) == 0, "avatar last bar bottom brown frame excluded");
            CHECK(countColor2(52, 96, 150) > 0, "avatar last bar collar kept");
            CHECK(outW2 <= 48, "avatar last bar width not stretched by bottom frame");
        }
    }
    // --- shell_avatar scaled-DPI strips (150% / 175%) ---
    {
        const uint32_t sizes[2][2] = {{291, 840}, {339, 980}};
        for (const auto& sz : sizes) {
            const uint32_t SW = sz[0], SH = sz[1];
            const double sx = SW / 194.0, sy = SH / 560.0;
            std::vector<uint8_t> strip(static_cast<size_t>(SW) * SH * 4, 0);
            auto setPx = [&](int x, int y, uint8_t r, uint8_t g, uint8_t b) {
                if (x < 0 || y < 0 || x >= static_cast<int>(SW) || y >= static_cast<int>(SH)) return;
                uint8_t* p = &strip[(static_cast<size_t>(y) * SW + static_cast<size_t>(x)) * 4];
                p[0] = r; p[1] = g; p[2] = b; p[3] = 255;
            };
            auto fillL = [&](double lx, double ly, double lw, double lh, uint8_t r, uint8_t g, uint8_t b) {
                const int x0 = static_cast<int>(std::lround(lx * sx)), x1 = static_cast<int>(std::lround((lx + lw) * sx));
                const int y0 = static_cast<int>(std::lround(ly * sy)), y1 = static_cast<int>(std::lround((ly + lh) * sy));
                for (int y = y0; y < y1; ++y) for (int x = x0; x < x1; ++x) setPx(x, y, r, g, b);
            };
            auto bordL = [&](double lx, double ly, double lw, double lh, double t, uint8_t r, uint8_t g, uint8_t b) {
                fillL(lx, ly, lw, t, r, g, b);
                fillL(lx, ly + lh - t, lw, t, r, g, b);
                fillL(lx, ly, t, lh, r, g, b);
                fillL(lx + lw - t, ly, t, lh, r, g, b);
            };
            fillL(0, 0, 194, 560, 214, 175, 124);
            bordL(2, 4, 189, 62, 3, 130, 255, 127);
            bordL(6, 7, 181, 56, 3, 148, 94, 49);
            fillL(44, 10, 2, 2, 90, 180, 90);
            fillL(24, 12, 39, 41, 20, 16, 14);
            fillL(26, 14, 35, 37, 150, 105, 70);
            fillL(30, 16, 27, 11, 40, 90, 200);
            fillL(40, 32, 8, 6, 222, 75, 53);
            fillL(32, 15, 23, 3, 110, 70, 38);
            fillL(32, 50, 22, 14, 96, 64, 44);
            fillL(38, 57, 10, 7, 150, 96, 52);
            fillL(10, 18, 1, 28, 96, 58, 32);
            uint32_t outW = 0, outH = 0;
            std::vector<uint8_t> bgra;
            const bool ok = shell_avatar::ProcessBarAvatarRgba(strip.data(), SW, SH, 0, 1, outW, outH, bgra);
            auto countColor = [&](uint8_t b, uint8_t g, uint8_t r) {
                size_t n = 0;
                for (size_t i = 0; i + 3 < bgra.size(); i += 4) if (bgra[i + 3] > 0 && bgra[i] == b && bgra[i + 1] == g && bgra[i + 2] == r) ++n;
                return n;
            };
            size_t greenish = 0;
            for (size_t i = 0; i + 3 < bgra.size(); i += 4) {
                if (bgra[i + 3] > 0 && bgra[i + 1] > bgra[i + 2] + 18 && bgra[i + 1] > bgra[i] + 18) ++greenish;
            }
            const std::string tag = std::to_string(SW);
            CHECK(ok, "avatar high-DPI strip succeeds " + tag);
            CHECK(countColor(200, 90, 40) > 0, "avatar high-DPI blue helmet kept " + tag);
            CHECK(countColor(52, 96, 150) > 0, "avatar high-DPI collar kept " + tag);
            CHECK(countColor(38, 70, 110) > 0, "avatar high-DPI hat shadow kept " + tag);
            CHECK(countColor(70, 105, 150) > 0, "avatar high-DPI skin kept " + tag);
            CHECK(countColor(127, 255, 130) == 0, "avatar high-DPI green frame gone " + tag);
            CHECK(greenish == 0, "avatar high-DPI no greenish pixels " + tag);
        }
    }
    // --- shell_users::UsersJsonStore + 126-129 loopback (temp dir only) ---
    {
        const fs::path base = fs::temp_directory_path() / L"mh-users-store-test";
        std::error_code tec;
        fs::remove_all(base, tec);
        fs::create_directories(base, tec);
        const fs::path usersPath = base / L"RecMoleHero" / L"Users.json";
        shell_users::UsersJsonStore store;
        store.SetPath(usersPath);
        CHECK(store.GetUsersJson() == "[]", "UsersJsonStore missing file returns []");
        const std::string full = "[{\"id\":1001,\"nickName\":\"原物质罗刹1\",\"pwd\":\"secret1\",\"level\":18,\"showerClothInfo\":\"1001,1002\"},{\"id\":\"1002\",\"nickName\":\"Beta\",\"level\":60}]";
        CHECK(store.SaveUsersJson(full), "UsersJsonStore saves full table");
        CHECK(store.GetUsersJson() == full, "UsersJsonStore reads back exact table");
        CHECK(store.UpsertSingleUserJson("{\"id\":1001,\"nickName\":\"新名字\",\"level\":19}"), "UsersJsonStore upserts existing id");
        const std::string afterUp = store.GetUsersJson();
        CHECK(afterUp.find("\"pwd\":\"secret1\"") != std::string::npos && afterUp.find("新名字") != std::string::npos && afterUp.find("\"level\":19") != std::string::npos && afterUp.find("Beta") != std::string::npos, "UsersJsonStore upsert preserves pwd and updates fields");
        CHECK(store.UpsertSingleUserJson("{\"accountID\":\"1003\",\"nickName\":\"Gamma\"}"), "UsersJsonStore appends by accountID");
        CHECK(store.RemoveSingleUser(1002), "UsersJsonStore removes by numeric-string id");
        const std::string afterRm = store.GetUsersJson();
        CHECK(afterRm.find("Beta") == std::string::npos && afterRm.find("新名字") != std::string::npos && afterRm.find("Gamma") != std::string::npos, "UsersJsonStore removal keeps other entries");
        {
            std::ofstream bom(usersPath, std::ios::binary | std::ios::trunc);
            bom << "\xEF\xBB\xBF" << afterRm;
        }
        CHECK(store.GetUsersJson() == afterRm, "UsersJsonStore strips UTF-8 BOM");
        MultiClientsServer server2;
        server2.SetUsersJsonPath(usersPath);
        std::string err2;
        CHECK(server2.Start("127.0.0.1", 0, err2), "users-store server starts on port 0");
        const uint16_t port2 = server2.GetSnapshot().port;
        Packet pkt;
        TestClient c2;
        CHECK(c2.Connect(port2), "users-store client connects");
        CHECK(c2.SendPacket(0, kCmdGetPid, "") && c2.RecvPacket(pkt) && c2.RecvPacket(pkt) && pkt.cmd == kCmdGetPid, "users-store client handshake");
        c2.mappedPid = pkt.pid;
        auto recvUsers = [&]() {
            if (!c2.SendPacket(c2.mappedPid, 127, "") || !c2.RecvUntil(pkt, 127) || pkt.payload.size() < 4) return std::string{};
            const uint32_t len = ReadU32LE(reinterpret_cast<const uint8_t*>(pkt.payload.data()));
            if (4ull + len > pkt.payload.size()) return std::string{};
            return pkt.payload.substr(4, len);
        };
        CHECK(recvUsers() == afterRm, "127 returns stored users json (BOM stripped)");
        const std::string full2 = "[{\"id\":2001,\"nickName\":\"SocketOne\",\"pwd\":\"pw9\",\"level\":33}]";
        { std::string p126; AppendU32LE(p126, static_cast<uint32_t>(full2.size())); p126 += full2;
          CHECK(c2.SendPacket(c2.mappedPid, 126, p126), "126 sends full users table"); }
        CHECK(recvUsers() == full2, "127 reads back 126-saved table");
        { std::string p128; const std::string obj = "{\"id\":2001,\"nickName\":\"SocketTwo\"}"; AppendU32LE(p128, static_cast<uint32_t>(obj.size())); p128 += obj;
          CHECK(c2.SendPacket(c2.mappedPid, 128, p128), "128 sends single upsert"); }
        { const std::string merged = recvUsers();
          CHECK(merged.find("SocketTwo") != std::string::npos && merged.find("\"pwd\":\"pw9\"") != std::string::npos, "128 upsert preserves stored pwd"); }
        { std::string p129; AppendU32LE(p129, 2001);
          CHECK(c2.SendPacket(c2.mappedPid, 129, p129), "129 sends remove userID"); }
        CHECK(recvUsers() == "[]", "129 removal empties user list");
        c2.Close();
        server2.Stop();
        const fs::path savesRoot = base / L"saves";
        fs::create_directories(savesRoot / L"slot-2", tec);
        fs::create_directories(savesRoot / L"slot-3", tec);
        { std::ofstream f1(savesRoot / L"slot-2" / L"foo.sol"); f1 << "x"; }
        { std::ofstream f2(savesRoot / L"slot-3" / L"bar.sol"); f2 << "x"; }
        const fs::path primary = base / L"primary";
        fs::create_directories(primary / L"localhost" / L"common", tec);
        { std::ofstream f3(primary / L"localhost" / L"common" / L"mole2_login.sol"); f3 << "x"; }
        { std::ofstream f4(primary / L"localhost" / L"other_game.sol"); f4 << "x"; }
        shell_users::ClearLegacyRuffleLoginSaves(primary, base);
        CHECK(!fs::exists(savesRoot / L"slot-2", tec) && !fs::exists(savesRoot / L"slot-3", tec) &&
              !fs::exists(primary / L"localhost" / L"common" / L"mole2_login.sol", tec) &&
              fs::exists(primary / L"localhost" / L"other_game.sol", tec),
              "ClearLegacyRuffleLoginSaves removes slot dirs and login sols only");
        fs::remove_all(base, tec);
    }
    std::cout << "passed=" << g_pass << " failed=" << g_fail << "\n";
    WSACleanup();
    return g_fail == 0 ? 0 : 1;
}
