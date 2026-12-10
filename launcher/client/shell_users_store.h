#pragma once

// Lossless access to the original launcher account file
// (%APPDATA%\RecMoleHero\Users.json) plus one-time cleanup of legacy
// Ruffle login saves. The JSON layer is a hand-written strict scanner:
// it validates structure while preserving the original bytes of every
// element, so unknown fields (pwd, showerClothInfo, ...) survive any
// rewrite untouched. An empty path disables the store completely
// (reads return "[]", writes are ignored) so offline tests can never
// touch a real user profile.

#include <windows.h>
#include <shlobj.h>

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <cwctype>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <string>
#include <system_error>
#include <utility>
#include <vector>

namespace shell_users {

namespace detail {

inline bool IsWs(char c) { return c == ' ' || c == '\t' || c == '\r' || c == '\n'; }

inline void SkipWs(const std::string& s, size_t& i) {
    while (i < s.size() && IsWs(s[i])) ++i;
}

inline std::string Trimmed(const std::string& s) {
    size_t b = 0;
    while (b < s.size() && IsWs(s[b])) ++b;
    size_t e = s.size();
    while (e > b && IsWs(s[e - 1])) --e;
    return s.substr(b, e - b);
}

inline std::string StripBomAndTrim(std::string s) {
    if (s.size() >= 3 && static_cast<unsigned char>(s[0]) == 0xEF &&
        static_cast<unsigned char>(s[1]) == 0xBB && static_cast<unsigned char>(s[2]) == 0xBF) {
        s.erase(0, 3);
    }
    return Trimmed(s);
}

inline std::string UnescapeQuoted(const std::string& raw) {
    std::string out;
    if (raw.size() < 2) return out;
    for (size_t i = 1; i + 1 < raw.size();) {
        const char c = raw[i++];
        if (c == '\\' && i + 1 < raw.size()) {
            const char e = raw[i++];
            if (e == 'u' && i + 4 < raw.size()) {
                unsigned v = 0;
                for (int k = 0; k < 4; ++k) {
                    const char h = raw[i++];
                    v <<= 4;
                    v += (h >= '0' && h <= '9') ? static_cast<unsigned>(h - '0')
                         : (h >= 'a' && h <= 'f') ? static_cast<unsigned>(h - 'a' + 10)
                         : (h >= 'A' && h <= 'F') ? static_cast<unsigned>(h - 'A' + 10) : 0u;
                }
                out.push_back(v < 128 ? static_cast<char>(v) : '?');
            } else if (e == 'n') out.push_back('\n');
            else if (e == 't') out.push_back('\t');
            else if (e == 'r') out.push_back('\r');
            else if (e == 'b') out.push_back('\b');
            else if (e == 'f') out.push_back('\f');
            else out.push_back(e);
        } else {
            out.push_back(c);
        }
    }
    return out;
}

inline bool ScanString(const std::string& s, size_t& i) {
    if (i >= s.size() || s[i] != '"') return false;
    ++i;
    while (i < s.size()) {
        const char c = s[i++];
        if (c == '"') return true;
        if (c == '\\') {
            if (i >= s.size()) return false;
            const char e = s[i++];
            if (e == 'u') {
                if (i + 4 > s.size()) return false;
                for (int k = 0; k < 4; ++k) {
                    if (!std::isxdigit(static_cast<unsigned char>(s[i++]))) return false;
                }
            } else if (e != '"' && e != '\\' && e != '/' && e != 'b' && e != 'f' && e != 'n' && e != 'r' && e != 't') {
                return false;
            }
        } else if (static_cast<unsigned char>(c) < 0x20) {
            return false;
        }
    }
    return false;
}

inline bool ScanNumber(const std::string& s, size_t& i) {
    if (i < s.size() && s[i] == '-') ++i;
    if (i >= s.size() || !std::isdigit(static_cast<unsigned char>(s[i]))) return false;
    if (s[i] == '0') {
        ++i;
    } else {
        while (i < s.size() && std::isdigit(static_cast<unsigned char>(s[i]))) ++i;
    }
    if (i < s.size() && s[i] == '.') {
        ++i;
        if (i >= s.size() || !std::isdigit(static_cast<unsigned char>(s[i]))) return false;
        while (i < s.size() && std::isdigit(static_cast<unsigned char>(s[i]))) ++i;
    }
    if (i < s.size() && (s[i] == 'e' || s[i] == 'E')) {
        ++i;
        if (i < s.size() && (s[i] == '+' || s[i] == '-')) ++i;
        if (i >= s.size() || !std::isdigit(static_cast<unsigned char>(s[i]))) return false;
        while (i < s.size() && std::isdigit(static_cast<unsigned char>(s[i]))) ++i;
    }
    return true;
}

inline bool ScanValue(const std::string& s, size_t& i, int depth) {
    if (depth > 64) return false;
    SkipWs(s, i);
    if (i >= s.size()) return false;
    const char c = s[i];
    if (c == '"') return ScanString(s, i);
    if (c == '{') {
        ++i;
        SkipWs(s, i);
        if (i < s.size() && s[i] == '}') { ++i; return true; }
        for (;;) {
            SkipWs(s, i);
            if (!ScanString(s, i)) return false;
            SkipWs(s, i);
            if (i >= s.size() || s[i] != ':') return false;
            ++i;
            if (!ScanValue(s, i, depth + 1)) return false;
            SkipWs(s, i);
            if (i < s.size() && s[i] == ',') { ++i; continue; }
            if (i < s.size() && s[i] == '}') { ++i; return true; }
            return false;
        }
    }
    if (c == '[') {
        ++i;
        SkipWs(s, i);
        if (i < s.size() && s[i] == ']') { ++i; return true; }
        for (;;) {
            if (!ScanValue(s, i, depth + 1)) return false;
            SkipWs(s, i);
            if (i < s.size() && s[i] == ',') { ++i; continue; }
            if (i < s.size() && s[i] == ']') { ++i; return true; }
            return false;
        }
    }
    if (c == 't') return s.compare(i, 4, "true") == 0 ? (i += 4, true) : false;
    if (c == 'f') return s.compare(i, 5, "false") == 0 ? (i += 5, true) : false;
    if (c == 'n') return s.compare(i, 4, "null") == 0 ? (i += 4, true) : false;
    return ScanNumber(s, i);
}

inline bool ParseTopArray(const std::string& s, std::vector<std::pair<size_t, size_t>>& elems) {
    elems.clear();
    size_t i = 0;
    SkipWs(s, i);
    if (i >= s.size() || s[i] != '[') return false;
    ++i;
    SkipWs(s, i);
    if (i < s.size() && s[i] == ']') {
        ++i;
        SkipWs(s, i);
        return i == s.size();
    }
    for (;;) {
        SkipWs(s, i);
        const size_t b = i;
        if (!ScanValue(s, i, 0)) return false;
        elems.emplace_back(b, i);
        SkipWs(s, i);
        if (i < s.size() && s[i] == ',') { ++i; continue; }
        if (i < s.size() && s[i] == ']') { ++i; break; }
        return false;
    }
    SkipWs(s, i);
    return i == s.size();
}

inline bool IsTopArray(const std::string& s) {
    std::vector<std::pair<size_t, size_t>> dummy;
    return ParseTopArray(s, dummy);
}

inline bool IsTopObject(const std::string& s) {
    size_t i = 0;
    SkipWs(s, i);
    if (i >= s.size() || s[i] != '{') return false;
    if (!ScanValue(s, i, 0)) return false;
    SkipWs(s, i);
    return i == s.size();
}

struct Member {
    std::string key;
    size_t v0 = 0, v1 = 0;
};

inline bool TopMembers(const std::string& obj, std::vector<Member>& out) {
    out.clear();
    size_t i = 0;
    SkipWs(obj, i);
    if (i >= obj.size() || obj[i] != '{') return false;
    ++i;
    SkipWs(obj, i);
    if (i < obj.size() && obj[i] == '}') return true;
    for (;;) {
        SkipWs(obj, i);
        const size_t ks = i;
        if (!ScanString(obj, i)) return false;
        std::string key = UnescapeQuoted(obj.substr(ks, i - ks));
        SkipWs(obj, i);
        if (i >= obj.size() || obj[i] != ':') return false;
        ++i;
        SkipWs(obj, i);
        const size_t vs = i;
        if (!ScanValue(obj, i, 0)) return false;
        out.push_back(Member{key, vs, i});
        SkipWs(obj, i);
        if (i < obj.size() && obj[i] == ',') { ++i; continue; }
        if (i < obj.size() && obj[i] == '}') return true;
        return false;
    }
}

inline std::string NormalizeNumericId(std::string raw) {
    raw = Trimmed(std::move(raw));
    bool neg = false;
    size_t p = 0;
    if (!raw.empty() && raw[0] == '-') { neg = true; p = 1; }
    if (p >= raw.size()) return {};
    for (size_t k = p; k < raw.size(); ++k) {
        if (!std::isdigit(static_cast<unsigned char>(raw[k]))) return {};
    }
    while (p + 1 < raw.size() && raw[p] == '0') ++p;
    std::string digits = raw.substr(p);
    if (digits == "0") neg = false;
    return neg ? ("-" + digits) : digits;
}

inline std::string NumericFieldValue(const std::string& objText, const std::string& key) {
    std::vector<Member> ms;
    if (!TopMembers(objText, ms)) return {};
    for (const Member& m : ms) {
        if (m.key != key) continue;
        const std::string v = objText.substr(m.v0, m.v1 - m.v0);
        if (!v.empty() && v.front() == '"') return NormalizeNumericId(UnescapeQuoted(v));
        return NormalizeNumericId(v);
    }
    return {};
}

inline std::string ExtractId(const std::string& objText) {
    const std::string id = NumericFieldValue(objText, "id");
    if (!id.empty()) return id;
    return NumericFieldValue(objText, "accountID");
}

inline bool MatchesUserId(const std::string& elemText, uint32_t userID) {
    const std::string want = std::to_string(userID);
    return NumericFieldValue(elemText, "id") == want || NumericFieldValue(elemText, "accountID") == want;
}

inline std::string JoinArray(const std::vector<std::string>& elems) {
    std::string out = "[";
    for (size_t i = 0; i < elems.size(); ++i) {
        if (i) out.push_back(',');
        out += elems[i];
    }
    out.push_back(']');
    return out;
}

}  // namespace detail

inline std::filesystem::path DefaultOriginalUsersJsonPath() {
    PWSTR raw = nullptr;
    if (FAILED(SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &raw)) || !raw) return {};
    std::filesystem::path p(raw);
    CoTaskMemFree(raw);
    return p / L"RecMoleHero" / L"Users.json";
}

class UsersJsonStore {
public:
    void SetPath(const std::filesystem::path& p) {
        std::lock_guard<std::mutex> lock(mutex_);
        path_ = p;
    }

    std::string GetUsersJson() {
        std::lock_guard<std::mutex> lock(mutex_);
        if (path_.empty()) return "[]";
        std::vector<std::pair<size_t, size_t>> elems;
        const std::string text = ReadNormalizedLocked();
        if (detail::ParseTopArray(text, elems)) return text;
        return "[]";
    }

    bool SaveUsersJson(const std::string& jsonArray) {
        std::lock_guard<std::mutex> lock(mutex_);
        if (path_.empty()) return false;
        const std::string text = detail::Trimmed(jsonArray);
        if (!detail::IsTopArray(text)) return false;
        if (IsExistingCorruptLocked()) return false;
        return WriteAtomicLocked(text);
    }

    bool UpsertSingleUserJson(const std::string& jsonObj) {
        std::lock_guard<std::mutex> lock(mutex_);
        if (path_.empty()) return false;
        const std::string obj = detail::Trimmed(jsonObj);
        if (!detail::IsTopObject(obj)) return false;
        if (IsExistingCorruptLocked()) return false;
        std::vector<std::string> elems = ReadElementsLocked();
        const std::string newId = detail::ExtractId(obj);
        std::string inserted = obj;
        for (size_t i = 0; i < elems.size(); ++i) {
            if (newId.empty() || detail::ExtractId(elems[i]) != newId) continue;
            // Preserve an existing "pwd" the incoming object lacks (the
            // panel login flow re-saves accounts without the password).
            std::vector<detail::Member> newMembers, oldMembers;
            const bool newHasPwd = detail::TopMembers(obj, newMembers) &&
                std::any_of(newMembers.begin(), newMembers.end(), [](const detail::Member& m) { return m.key == "pwd"; });
            if (!newHasPwd && detail::TopMembers(elems[i], oldMembers)) {
                for (const detail::Member& m : oldMembers) {
                    if (m.key != "pwd") continue;
                    const std::string pwd = elems[i].substr(m.v0, m.v1 - m.v0);
                    if (inserted.size() <= 2) {
                        inserted = "{\"pwd\":" + pwd + "}";
                    } else {
                        inserted = inserted.substr(0, inserted.size() - 1) + ",\"pwd\":" + pwd + "}";
                    }
                    break;
                }
            }
            elems[i] = inserted;
            return WriteAtomicLocked(detail::JoinArray(elems));
        }
        elems.push_back(inserted);
        return WriteAtomicLocked(detail::JoinArray(elems));
    }

    bool RemoveSingleUser(uint32_t userID) {
        std::lock_guard<std::mutex> lock(mutex_);
        if (path_.empty()) return false;
        if (IsExistingCorruptLocked()) return false;
        std::vector<std::string> elems = ReadElementsLocked();
        std::vector<std::string> kept;
        for (const std::string& elem : elems) {
            if (!detail::MatchesUserId(elem, userID)) kept.push_back(elem);
        }
        return WriteAtomicLocked(detail::JoinArray(kept));
    }

private:
    std::string ReadNormalizedLocked() const {
        std::ifstream in(path_, std::ios::binary);
        if (!in) return {};
        std::string data((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        return detail::StripBomAndTrim(std::move(data));
    }

    std::vector<std::string> ReadElementsLocked() const {
        const std::string text = ReadNormalizedLocked();
        std::vector<std::pair<size_t, size_t>> spans;
        std::vector<std::string> elems;
        if (!detail::ParseTopArray(text, spans)) return elems;
        for (const auto& sp : spans) elems.push_back(text.substr(sp.first, sp.second - sp.first));
        return elems;
    }

    // Existing but non-empty invalid JSON must never be overwritten:
    // back it up to <Users.json>.corrupt.bak (best effort) and refuse.
    // Missing or purely empty files are not corrupt and may be written.
    bool IsExistingCorruptLocked() const {
        if (path_.empty()) return false;
        std::error_code ec;
        if (!std::filesystem::exists(path_, ec) || ec) return false;
        const std::string text = ReadNormalizedLocked();
        if (text.empty()) return false;
        std::vector<std::pair<size_t, size_t>> spans;
        if (detail::ParseTopArray(text, spans)) return false;
        const std::filesystem::path backup(path_.wstring() + L".corrupt.bak");
        std::error_code bec;
        std::filesystem::copy_file(path_, backup, std::filesystem::copy_options::overwrite_existing, bec);
        return true;
    }

    bool WriteAtomicLocked(const std::string& content) {
        std::error_code ec;
        const std::filesystem::path parent = path_.parent_path();
        if (!parent.empty()) std::filesystem::create_directories(parent, ec);
        const std::filesystem::path tmp = std::filesystem::path(path_.wstring() + L".tmp");
        {
            std::ofstream out(tmp, std::ios::binary | std::ios::trunc);
            if (!out) return false;
            out << content;
            out.flush();
            if (!out) return false;
        }
        return MoveFileExW(tmp.c_str(), path_.c_str(),
                           MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) != FALSE;
    }

    std::filesystem::path path_;
    mutable std::mutex mutex_;
};

// One-time legacy cleanup by path/name only; file contents are never read.
inline void ClearLegacyRuffleLoginSaves(const std::filesystem::path& primarySavesDir,
                                        const std::filesystem::path& stateDir) {
    namespace fs = std::filesystem;
    std::error_code ec;
    const fs::path slotRoot = stateDir / L"saves";
    if (fs::exists(slotRoot, ec)) {
        std::vector<fs::path> dirs;
        for (fs::directory_iterator it(slotRoot, ec), end; !ec && it != end; it.increment(ec)) {
            std::error_code ec2;
            if (it->is_directory(ec2) && it->path().filename().wstring().rfind(L"slot-", 0) == 0)
                dirs.push_back(it->path());
        }
        for (const fs::path& d : dirs) fs::remove_all(d, ec);
        fs::remove(slotRoot, ec);  // only succeeds when empty
    }
    if (fs::exists(primarySavesDir, ec)) {
        std::vector<fs::path> hits;
        for (fs::recursive_directory_iterator it(primarySavesDir, ec), end; !ec && it != end; it.increment(ec)) {
            std::error_code ec2;
            if (!it->is_regular_file(ec2)) continue;
            std::wstring name = it->path().filename().wstring();
            std::transform(name.begin(), name.end(), name.begin(), [](wchar_t c) {
                return static_cast<wchar_t>(std::towlower(c));
            });
            if (name == L"mole2_login.sol") hits.push_back(it->path());
        }
        for (const fs::path& p : hits) fs::remove(p, ec);
    }
}

}  // namespace shell_users

