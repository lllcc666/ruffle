// WebView2 desktop shell and embedded native game surface.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <windowsx.h>
#include <dwmapi.h>
#include <bcrypt.h>
#include <shellapi.h>
#include <shlobj.h>
#include <wincodec.h>
#include <wrl.h>
#include <WebView2.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <limits>
#include <locale>
#include <map>
#include <memory>
#include <set>
#include <sstream>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "client_embedded.h"
#include "shell_navigation.h"
#include "shell_paths.h"
#include "shell_viewport.h"
#include "shell_multiclients.h"
#include "shell_avatar.h"
#include "shell_users_store.h"
#include "shell_audio.h"

namespace fs = std::filesystem;
using Microsoft::WRL::Callback;
using Microsoft::WRL::ComPtr;

namespace {
using shell_paths::EnsureDirectory;
using shell_paths::SeparateGameAndState;

constexpr wchar_t kTitle[] = L"摩尔勇士";
constexpr wchar_t kWindowClass[] = L"MoleHero.WebViewDesktop";
constexpr UINT_PTR kTimerBase = 100;
constexpr UINT_PTR kAvatarCaptureTimer = 98;
constexpr UINT_PTR kAudioMuteTimer = 97;
constexpr UINT_PTR kSidebarAnimTimer = 99;
constexpr int kMaxSessions = 6;
constexpr UINT kInitialNavigationRejected = WM_APP + 1;
constexpr UINT kProcessExited = WM_APP + 2;
constexpr UINT kResizeRuntime = WM_APP + 0x431;
constexpr UINT kCaptureRightStrip = WM_APP + 0x432;
constexpr UINT kRightStripCaptured = WM_APP + 0x433;
constexpr UINT kMultiClientsEvent = WM_APP + 3;
// Expanded client size in DIP: left padding 10 + side panel 244 + gap 10 +
// game viewport 990 + right padding 10 = 1264 wide; top resize band 3 +
// topbar 44 + top gap 4 + game viewport 560 + bottom padding 10 = 621 high
// (WebView2 surface height 618). Collapsing the sidebar shrinks the window
// by the sidebar delta (panel 244 + gap 10) to kCollapsedClientW.
constexpr int kSidebarDeltaW = 254;
constexpr int kExpandedClientW = 1264;
constexpr int kCollapsedClientW = 1010;
constexpr int kTopResizeBand = 3;
constexpr int kDefaultWebViewH = 618;
constexpr int kDefaultClientH = 621;

// DWM window attributes available since Windows 11 (build 22000).
#ifndef DWMWA_WINDOW_CORNER_PREFERENCE
#define DWMWA_WINDOW_CORNER_PREFERENCE 33
#endif
#ifndef DWMWA_BORDER_COLOR
#define DWMWA_BORDER_COLOR 34
#endif
#ifndef DWMWCP_ROUND
#define DWMWCP_ROUND 2
#endif

struct Handle {
    HANDLE h = nullptr;
    Handle() = default;
    explicit Handle(HANDLE v) : h(v) {}
    ~Handle() { reset(); }
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    explicit operator bool() const { return h && h != INVALID_HANDLE_VALUE; }
    HANDLE release() { HANDLE v = h; h = nullptr; return v; }
    void reset(HANDLE v = nullptr) { if (*this) CloseHandle(h); h = v; }
};

std::wstring SystemMessage(DWORD err) {
    wchar_t* buf = nullptr;
    const DWORD n = FormatMessageW(FORMAT_MESSAGE_ALLOCATE_BUFFER | FORMAT_MESSAGE_FROM_SYSTEM |
        FORMAT_MESSAGE_IGNORE_INSERTS, nullptr, err, 0, reinterpret_cast<wchar_t*>(&buf), 0, nullptr);
    std::wstring s = n && buf ? std::wstring(buf, n) : L"错误代码 " + std::to_wstring(err);
    if (buf) LocalFree(buf);
    while (!s.empty() && (s.back() == L'\r' || s.back() == L'\n' || s.back() == L' ')) s.pop_back();
    return s;
}

class Sha256 {
    BCRYPT_ALG_HANDLE alg_ = nullptr;
    BCRYPT_HASH_HANDLE hash_ = nullptr;
    std::vector<UCHAR> obj_;
    bool ok_ = false;
public:
    Sha256() {
        DWORD len = 0, ret = 0;
        if (BCryptOpenAlgorithmProvider(&alg_, BCRYPT_SHA256_ALGORITHM, nullptr, 0) < 0 ||
            BCryptGetProperty(alg_, BCRYPT_OBJECT_LENGTH, reinterpret_cast<PUCHAR>(&len), sizeof(len), &ret, 0) < 0) return;
        obj_.resize(len);
        ok_ = BCryptCreateHash(alg_, &hash_, obj_.data(), len, nullptr, 0, 0) >= 0;
    }
    ~Sha256() { if (hash_) BCryptDestroyHash(hash_); if (alg_) BCryptCloseAlgorithmProvider(alg_, 0); }
    bool add(const void* p, DWORD n) { return ok_ && BCryptHashData(hash_, const_cast<PUCHAR>(static_cast<const UCHAR*>(p)), n, 0) >= 0; }
    bool finish(std::wstring_view expected) {
        std::array<UCHAR, 32> d{};
        if (!ok_ || BCryptFinishHash(hash_, d.data(), static_cast<ULONG>(d.size()), 0) < 0) return false;
        static constexpr wchar_t hex[] = L"0123456789abcdef";
        wchar_t out[64];
        for (size_t i = 0; i < 32; ++i) { out[i * 2] = hex[d[i] >> 4]; out[i * 2 + 1] = hex[d[i] & 15]; }
        return std::wstring_view(out, 64) == expected;
    }
};

bool HashFile(const fs::path& path, std::wstring_view expected, DWORD expectedSize = 0) {
    Handle f(CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                         nullptr, OPEN_EXISTING, FILE_FLAG_SEQUENTIAL_SCAN, nullptr));
    if (!f) return false;
    LARGE_INTEGER sz{};
    if (expectedSize && (!GetFileSizeEx(f.h, &sz) || sz.QuadPart != expectedSize)) return false;
    Sha256 h;
    std::vector<BYTE> buf(256 * 1024);
    for (DWORD n = 0;;) {
        if (!ReadFile(f.h, buf.data(), static_cast<DWORD>(buf.size()), &n, nullptr)) return false;
        if (!n) return h.finish(expected);
        if (!h.add(buf.data(), n)) return false;
    }
}

struct EmbeddedResource {
    const HRSRC info; const DWORD size;
    explicit EmbeddedResource(WORD id) : info(FindResourceW(nullptr, MAKEINTRESOURCEW(id), RT_RCDATA)), size(info ? SizeofResource(nullptr, info) : 0) {}
    const void* data() const { const HGLOBAL h = info ? LoadResource(nullptr, info) : nullptr; return h ? LockResource(h) : nullptr; }
};

bool ExtractResource(WORD id, const fs::path& dst, std::wstring_view expected, std::wstring& err) {
    const EmbeddedResource res(id); const DWORD len = res.size;
    if (!len) { err = L"程序内置组件校验失败，请重新获取完整文件。"; return false; }
    if (!EnsureDirectory(dst.parent_path(), err)) return false;
    // Fast warm-start: verify existing file first so we never page in the 28 MB embedded RCDATA.
    if (HashFile(dst, expected, len)) return true;

    const void* bytes = res.data();
    Sha256 srcHash;
    if (!bytes || !srcHash.add(bytes, len) || !srcHash.finish(expected)) {
        err = L"程序内置组件校验失败，请重新获取完整文件。"; return false;
    }
    const fs::path tmp = dst.wstring() + L"." + std::to_wstring(GetCurrentProcessId()) + L"." + std::to_wstring(GetTickCount64()) + L".tmp";
    Handle f(CreateFileW(tmp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!f) { err = L"无法写入程序组件：" + SystemMessage(GetLastError()); return false; }
    DWORD written = 0;
    const bool ok = WriteFile(f.h, bytes, len, &written, nullptr) && written == len;
    f.reset();
    if (!ok) { DeleteFileW(tmp.c_str()); err = L"写入组件后校验失败，请检查磁盘和访问权限。"; return false; }
    if (!MoveFileExW(tmp.c_str(), dst.c_str(), MOVEFILE_REPLACE_EXISTING)) {
        const DWORD fail = GetLastError();
        DeleteFileW(tmp.c_str());
        if (HashFile(dst, expected, len)) return true;
        err = L"无法安装程序组件：" + SystemMessage(fail); return false;
    }
    if (!HashFile(dst, expected, len)) { err = L"已安装组件的校验结果不匹配。"; return false; }
    return true;
}

std::wstring QuoteArg(std::wstring_view s) {
    std::wstring r(1, L'"');
    size_t bs = 0;
    for (wchar_t c : s) {
        if (c == L'\\') ++bs;
        else if (c == L'"') { r.append(bs * 2 + 1, L'\\'); r.push_back(c); bs = 0; }
        else { r.append(bs, L'\\'); bs = 0; r.push_back(c); }
    }
    return r.append(bs * 2, L'\\').append(1, L'"');
}

std::vector<wchar_t> ChildEnv(HWND parent, const fs::path& panicLog, const fs::path& stripPath) {
    LPWCH blk = GetEnvironmentStringsW();
    if (!blk) return {};
    std::vector<std::wstring> entries;
    constexpr std::wstring_view drop[] = {L"MOLEHERO_PARENT_HWND=", L"MOLEHERO_STRIP_CAPTURE_PATH=", L"MOLEHERO_PANIC_LOG=", L"RUST_LOG="};
    for (const wchar_t* p = blk; *p; p += wcslen(p) + 1) {
        bool skip = false;
        for (auto k : drop) if (_wcsnicmp(p, k.data(), k.size()) == 0) { skip = true; break; }
        if (!skip) entries.emplace_back(p);
    }
    FreeEnvironmentStringsW(blk);
    entries.push_back(L"MOLEHERO_PARENT_HWND=" + std::to_wstring(reinterpret_cast<intptr_t>(parent)));
    entries.push_back(L"MOLEHERO_PANIC_LOG=" + panicLog.wstring());
    entries.push_back(L"MOLEHERO_STRIP_CAPTURE_PATH=" + stripPath.wstring());
    entries.push_back(L"RUST_LOG=warn,ruffle=info,avm_trace=off");
    std::sort(entries.begin(), entries.end(), [](const auto& a, const auto& b) { return _wcsicmp(a.c_str(), b.c_str()) < 0; });
    std::vector<wchar_t> out;
    for (const auto& e : entries) { out.insert(out.end(), e.begin(), e.end()); out.push_back(L'\0'); }
    out.push_back(L'\0');
    return out;
}

bool IsFile(const fs::path& p) {
    const DWORD a = GetFileAttributesW(p.c_str());
    return a != INVALID_FILE_ATTRIBUTES && !(a & FILE_ATTRIBUTE_DIRECTORY);
}

bool ValidateMovie(const fs::path& movie, std::wstring& err) {
    if (!IsFile(movie)) { err = L"未找到 Client.swf。请将本程序放在游戏客户端目录中。"; return false; }
    if (_wcsicmp(movie.filename().c_str(), L"Client.swf") != 0) return true;
    constexpr const wchar_t* req[] = {
        L"config\\System.xml", L"config\\IP.xml", L"config\\dll.xml", L"login\\Login.swf",
        L"dll\\FontDLL.swf", L"dll\\HeroLibraryDLL.swf", L"res\\UI\\BaseUI.swf",
        L"dll\\NewDLL.swf", L"dll\\TaomeeLibraryDLL.swf", L"dll\\ClientCoreDLL.swf", L"dll\\ClientAppDLL.swf"
    };
    std::wstring missing;
    for (const wchar_t* rel : req) if (!IsFile(movie.parent_path() / rel)) missing += L"\n" + std::wstring(rel);
    if (!missing.empty()) { err = L"当前客户端目录缺少以下文件：" + missing + L"\n\n请将本程序放在完整客户端目录中。"; return false; }
    return true;
}

fs::path SelfPath() {
    std::vector<wchar_t> buf(32768, L'\0');
    const DWORD n = GetModuleFileNameW(nullptr, buf.data(), static_cast<DWORD>(buf.size()));
    return n && n < buf.size() ? fs::path(std::wstring(buf.data(), n)) : fs::path{};
}

void WriteSessionBanner(const fs::path& logDir, const std::wstring& suffix = L"") {
    SYSTEMTIME t{};
    GetLocalTime(&t);
    wchar_t ts[32];
    swprintf_s(ts, L"[%04u-%02u-%02u %02u:%02u:%02u]", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    const fs::path self = SelfPath();
    const std::wstring line = std::wstring(ts) + L" runtime-sha256=" + kRuntimeSha + L" host=" +
        (self.empty() ? L"?" : self.wstring()) + suffix + L"\n";
    Handle f(CreateFileW((logDir / L"host.log").c_str(), FILE_APPEND_DATA,
                         FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr));
    DWORD w = 0;
    if (f) WriteFile(f.h, line.data(), static_cast<DWORD>(line.size() * sizeof(wchar_t)), &w, nullptr);
}

bool PreparePreferences(const fs::path& dir, std::wstring& err) {
    if (!EnsureDirectory(dir, err)) return false;
    const fs::path p = dir / L"preferences.toml";
    Handle f(CreateFileW(p.c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!f) {
        const DWORD e = GetLastError();
        if ((e == ERROR_FILE_EXISTS || e == ERROR_ALREADY_EXISTS) && IsFile(p)) return true;
        err = L"无法准备输入法设置：" + SystemMessage(e); return false;
    }
    constexpr char body[] = "[ime]\nenabled = true\n";
    DWORD w = 0;
    const bool ok = WriteFile(f.h, body, static_cast<DWORD>(sizeof(body) - 1), &w, nullptr) && w == sizeof(body) - 1;
    f.reset();
    if (!ok) { DeleteFileW(p.c_str()); err = L"无法保存输入法设置。"; }
    return ok;
}

bool PrepareRuntime(const fs::path& state, const fs::path& saves, std::wstring& err) {
    return ExtractResource(1001, state / L"runtime" / kRuntimeSha / L"runtime.exe", kRuntimeSha, err) &&
           PreparePreferences(state / L"config", err) &&
           EnsureDirectory(state / L"cache" / L"log", err) && EnsureDirectory(saves, err);
}

std::wstring ResourceText(WORD id) {
    const EmbeddedResource res(id); const DWORD len = res.size;
    const char* p = static_cast<const char*>(res.data());
    if (!p || !len || len > 2 * 1024 * 1024 || len > INT_MAX) return {};
    const int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, p, static_cast<int>(len), nullptr, 0);
    if (!n) return {};
    std::wstring s(static_cast<size_t>(n), L'\0');
    return MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, p, static_cast<int>(len), s.data(), n) == n ? s : std::wstring{};
}

std::wstring JsonStr(std::wstring_view t) {
    std::wstring r = L"\"";
    for (wchar_t c : t) {
        if (c == L'"') r += L"\\\""; else if (c == L'\\') r += L"\\\\";
        else if (c == L'\n') r += L"\\n"; else if (c == L'\r') r += L"\\r";
        else if (c == L'\t') r += L"\\t"; else if (c >= 0x20) r.push_back(c);
    }
    return r + L"\"";
}

std::string Base64Encode(const std::vector<uint8_t>& data) {
    static constexpr char kTable[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string out;
    out.reserve(((data.size() + 2) / 3) * 4);
    for (size_t i = 0; i < data.size(); i += 3) {
        const size_t rem = data.size() - i;
        uint32_t v = static_cast<uint32_t>(data[i]) << 16;
        if (rem > 1) v |= static_cast<uint32_t>(data[i + 1]) << 8;
        if (rem > 2) v |= data[i + 2];
        out.push_back(kTable[(v >> 18) & 0x3F]);
        out.push_back(kTable[(v >> 12) & 0x3F]);
        out.push_back(rem > 1 ? kTable[(v >> 6) & 0x3F] : '=');
        out.push_back(rem > 2 ? kTable[v & 0x3F] : '=');
    }
    return out;
}

bool EncodeRgbaToPng(UINT width, UINT height, const std::vector<uint8_t>& bgra, std::vector<uint8_t>& outPng) {
    outPng.clear();
    if (!width || !height || bgra.size() < static_cast<size_t>(width) * height * 4) return false;
    ComPtr<IWICImagingFactory> factory;
    if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(factory.GetAddressOf())))) return false;
    ComPtr<IWICBitmap> bitmap;
    if (FAILED(factory->CreateBitmapFromMemory(width, height, GUID_WICPixelFormat32bppBGRA, width * 4, static_cast<UINT>(bgra.size()), const_cast<uint8_t*>(bgra.data()), bitmap.GetAddressOf()))) return false;
    HGLOBAL global = GlobalAlloc(GMEM_MOVEABLE, 0);
    if (!global) return false;
    ComPtr<IStream> stream;
    if (FAILED(CreateStreamOnHGlobal(global, FALSE, stream.GetAddressOf())) || !stream) { GlobalFree(global); return false; }
    ComPtr<IWICBitmapEncoder> encoder;
    bool ok = SUCCEEDED(factory->CreateEncoder(GUID_ContainerFormatPng, nullptr, encoder.GetAddressOf())) && encoder &&
              SUCCEEDED(encoder->Initialize(stream.Get(), WICBitmapEncoderNoCache));
    if (ok) {
        ComPtr<IWICBitmapFrameEncode> frame;
        ok = SUCCEEDED(encoder->CreateNewFrame(frame.GetAddressOf(), nullptr)) && frame && SUCCEEDED(frame->Initialize(nullptr)) &&
             SUCCEEDED(frame->SetSize(width, height)) && SUCCEEDED(frame->WriteSource(bitmap.Get(), nullptr)) &&
             SUCCEEDED(frame->Commit()) && SUCCEEDED(encoder->Commit());
    }
    if (ok) {
        LARGE_INTEGER zero{};
        ULARGE_INTEGER endPos{};
        ok = stream && SUCCEEDED(stream->Seek(zero, STREAM_SEEK_END, &endPos)) &&
             endPos.QuadPart > 0 && endPos.QuadPart <= 4 * 1024 * 1024;
        if (ok) {
            outPng.resize(static_cast<size_t>(endPos.QuadPart));
            ULONG read = 0;
            ok = SUCCEEDED(stream->Seek(zero, STREAM_SEEK_SET, nullptr)) &&
                 SUCCEEDED(stream->Read(outPng.data(), static_cast<ULONG>(outPng.size()), &read)) && read == outPng.size();
        }
    }
    stream.Reset();
    GlobalFree(global);
    if (!ok) outPng.clear();
    return ok;
}
struct ChildSearch { DWORD pid; HWND parent; HWND found; };
BOOL CALLBACK FindRuntimeChild(HWND w, LPARAM lp) {
    auto& s = *reinterpret_cast<ChildSearch*>(lp);
    DWORD pid = 0;
    GetWindowThreadProcessId(w, &pid);
    if (pid == s.pid && GetParent(w) == s.parent) { s.found = w; return FALSE; }
    return TRUE;
}

struct GameSession {
    int id = 0;
    HWND viewport = nullptr, child = nullptr;
    Handle process, job;
    HANDLE wait = nullptr;
    DWORD processId = 0;
    UINT_PTR timerId = 0;
    RECT placedVp{};
    SIZE reqSize{};
    bool stopping = false, restart = false, launched = false, removeOnExit = false;
    ULONGLONG stopTime = 0;
    std::wstring statusState = L"loading", statusMessage = L"正在准备客户端";
};

class Application : public std::enable_shared_from_this<Application> {
public:
    ~Application() { multiServer_.Stop(); JoinPrewarm(); KillAllSessionTimers(); if (shellBrush_) DeleteObject(shellBrush_); }

    bool Create(HINSTANCE inst, int show) {
        PWSTR raw = nullptr;
        if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_LocalAppData, KF_FLAG_DEFAULT, nullptr, &raw)) && raw) {
            const fs::path local(raw); CoTaskMemFree(raw);
            state_ = local / L"MoleHeroRuffle" / L"Desktop";
            saves_ = local / L"ruffle" / L"SharedObjects";
        }
        const fs::path self = SelfPath();
        if (!self.empty()) movie_ = self.parent_path() / L"Client.swf";
        if (state_.empty() || saves_.empty() || movie_.empty()) {
            MessageBoxW(nullptr, L"无法确定客户端或本地数据目录。", kTitle, MB_OK | MB_ICONERROR);
            return false;
        }
        std::wstring err;
        if (!shell_paths::PrepareShellProfile(movie_, state_, saves_, err)) {
            MessageBoxW(nullptr, err.c_str(), kTitle, MB_OK | MB_ICONERROR);
            return false;
        }
        // Pre-verify/extract runtime in parallel with WebView2 initialization.
        prewarm_ = std::thread([this, st = state_, sv = saves_]() {
            std::wstring e;
            prewarmOk_ = PrepareRuntime(st, sv, e);
        });

        WNDCLASSEXW cls{sizeof(cls), 0, WindowProc, 0, 0, inst, LoadIconW(nullptr, IDI_APPLICATION),
                        LoadCursorW(nullptr, IDC_ARROW),
                        shellBrush_ ? shellBrush_ : reinterpret_cast<HBRUSH>(COLOR_WINDOW + 1), nullptr, kWindowClass, nullptr};
        cls.hIconSm = cls.hIcon;
        if (!RegisterClassExW(&cls)) return false;
        HWND w = CreateWindowExW(0, kWindowClass, kTitle, WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                                 CW_USEDEFAULT, CW_USEDEFAULT, kExpandedClientW, DefaultClientH(), nullptr, nullptr, inst, this);
        if (!w) return false;
        ApplyWindowFrame(true);
        {
            // Default client area is exactly 1264 x 621 DIP, centered in the
            // current monitor's work area and clamped when the work area is
            // smaller than the requested frame.
            const int wantW = Scale(kExpandedClientW) + 2 * FrameX();
            const int wantH = DefaultClientH() + FrameY();
            MONITORINFO mi{sizeof(mi)};
            RECT work{0, 0, wantW, wantH};
            if (GetMonitorInfoW(MonitorFromWindow(window_, MONITOR_DEFAULTTONEAREST), &mi)) work = mi.rcWork;
            const int workW = static_cast<int>(work.right - work.left);
            const int workH = static_cast<int>(work.bottom - work.top);
            const int width = std::min(wantW, workW);
            const int height = std::min(wantH, workH);
            const int x = static_cast<int>(work.left) + std::max(0, (workW - width) / 2);
            const int y = static_cast<int>(work.top) + std::max(0, (workH - height) / 2);
            SetWindowPos(window_, nullptr, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
        sessions_.push_back(std::make_unique<GameSession>());
        sessions_.back()->id = 1;
        nextSessionId_ = 2;
        activeSessionId_ = 1;
        ShowWindow(w, show);
        UpdateWindow(w);
        LoadLauncherOptions();
        if (!optClearedRuffleAccounts_) {
            shell_users::ClearLegacyRuffleLoginSaves(saves_, state_);
            optClearedRuffleAccounts_ = true;
            SaveLauncherOptions();
        }
        ApplyAlwaysOnTop();
        StartMultiClientsServer();

        auto ready = Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>(
            [wk = weak_from_this()](HRESULT hr, ICoreWebView2Environment* env) -> HRESULT {
                if (auto a = wk.lock()) a->OnEnvironment(hr, env);
                return S_OK;
            });
        const fs::path profile = state_ / L"webview2";
        if (!ready || FAILED(CreateCoreWebView2EnvironmentWithOptions(nullptr, profile.c_str(), nullptr, ready.Get()))) {
            MessageBoxW(window_, L"无法初始化桌面界面。请检查 Microsoft Edge WebView2 Runtime 是否可用。", kTitle, MB_OK | MB_ICONERROR);
            DestroyWindow(window_);
            return false;
        }
        return true;
    }

private:
    HWND window_ = nullptr;
    HBRUSH shellBrush_ = CreateSolidBrush(RGB(0xF3, 0xF5, 0xF9));
    fs::path state_, saves_, movie_;
    std::thread prewarm_;
    bool prewarmOk_ = false;
    ShellNavigationGuard nav_;
    bool navReady_ = false, vpReady_ = false, closing_ = false, sidebarOpen_ = true;
    bool webHidden_ = false, suspendPending_ = false, dpiChanging_ = false;
    std::map<uint32_t, std::wstring> avatarDataUrls_;
    std::map<uint32_t, std::string> avatarSignatures_;
    std::set<uint32_t> avatarDiskChecked_;
    bool avatarCapturePending_ = false;
    int avatarCaptureRetries_ = 0;
    bool stripCaptureAwaiting_ = false;
    bool sidebarAnimRunning_ = false, sidebarAnimTargetOpen_ = true;
    ULONGLONG sidebarFreezeUntilMs_ = 0;
    bool vpForceSync_ = true;
    int animStartW_ = 0, animTargetW_ = 0, animStartX_ = 0, animTargetX_ = 0, animY_ = 0, animH_ = 0;
    LARGE_INTEGER animStartPerf_{}, animPerfFreq_{};
    unsigned int suspendGeneration_ = 0;
    RECT vpRect_{}, webBounds_{};
    int nextSessionId_ = 1;
    int activeSessionId_ = 1;
    std::vector<std::unique_ptr<GameSession>> sessions_;
    shell_multiclients::MultiClientsServer multiServer_;
    bool multiStarted_ = false;
    bool optSyncCrystal_ = true, optSyncChangeCard_ = true, optBgCpuSave_ = true, optAlwaysOnTop_ = false;
    bool optClearedRuffleAccounts_ = false;
    bool optMuteBgAudio_ = true;
    ComPtr<ICoreWebView2Environment> env_;
    ComPtr<ICoreWebView2Controller> ctrl_;
    ComPtr<ICoreWebView2> web_;

    void JoinPrewarm() { if (prewarm_.joinable()) prewarm_.join(); }
    struct WaitContext { HWND window; int sessionId; };
    static void UnregisterSessionWait(GameSession& s) { if (s.wait) { UnregisterWaitEx(s.wait, INVALID_HANDLE_VALUE); s.wait = nullptr; } }
    static void CALLBACK OnProcessWait(PVOID p, BOOLEAN) {
        auto* ctx = static_cast<WaitContext*>(p);
        PostMessageW(ctx->window, kProcessExited, static_cast<WPARAM>(ctx->sessionId), 0);
        delete ctx;
    }
    void KillAllSessionTimers() { for (auto& sp : sessions_) if (sp->timerId) KillTimer(window_, sp->timerId); KillTimer(window_, kAvatarCaptureTimer); KillTimer(window_, kSidebarAnimTimer); }
    GameSession* FindSession(int id) { for (auto& sp : sessions_) if (sp->id == id) return sp.get(); return nullptr; }
    GameSession* FindByTimer(UINT_PTR id) { for (auto& sp : sessions_) if (sp->timerId == id) return sp.get(); return nullptr; }
    GameSession* FindByProcessId(DWORD pid) { if (!pid) return nullptr; for (auto& sp : sessions_) if (sp->processId == pid) return sp.get(); return nullptr; }
    GameSession* ActiveSession() { return FindSession(activeSessionId_); }
    bool NoActiveProcesses() const { for (const auto& sp : sessions_) if (sp->process) return false; return true; }
    fs::path CacheDirFor(int id) const { return id <= 1 ? state_ / L"cache" : state_ / L"cache" / (L"slot-" + std::to_wstring(id)); }
    fs::path SavesDirFor(int id) const { return id <= 1 ? saves_ : state_ / L"saves" / (L"slot-" + std::to_wstring(id)); }

    static LRESULT CALLBACK WindowProc(HWND w, UINT m, WPARAM wp, LPARAM lp) {
        auto* a = reinterpret_cast<Application*>(GetWindowLongPtrW(w, GWLP_USERDATA));
        if (m == WM_NCCREATE) {
            a = static_cast<Application*>(reinterpret_cast<CREATESTRUCTW*>(lp)->lpCreateParams);
            a->window_ = w;
            SetWindowLongPtrW(w, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(a));
        }
        return a ? a->OnMessage(m, wp, lp) : DefWindowProcW(w, m, wp, lp);
    }

    int Scale(int v) const { const UINT d = GetDpiForWindow(window_); return MulDiv(v, d ? static_cast<int>(d) : 96, 96); }
    // Physical-pixel composition keeps the WebView >= 618 CSS px tall
    // (>= 560 CSS px game area) at every DPI, exactly 621 at 100%.
    int DefaultClientH() const { return Scale(kTopResizeBand) + Scale(kDefaultWebViewH); }
    int SidebarDeltaPx() const { return Scale(kExpandedClientW) - Scale(kCollapsedClientW); }
    bool SidebarFrozen() const {
        return window_ && !IsZoomed(window_) && vpReady_ &&
               (sidebarAnimRunning_ || (sidebarFreezeUntilMs_ != 0 && GetTickCount64() < sidebarFreezeUntilMs_));
    }
    int FrameX() const {
        const UINT dpi = GetDpiForWindow(window_);
        const UINT d = dpi ? dpi : 96;
        return GetSystemMetricsForDpi(SM_CXFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d);
    }
    int FrameY() const {
        const UINT dpi = GetDpiForWindow(window_);
        const UINT d = dpi ? dpi : 96;
        return GetSystemMetricsForDpi(SM_CYFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d);
    }
    void ApplyWindowFrame(bool active = true) {
        if (!window_) return;
        // A 1px bottom margin is fully covered by the WebView2 surface, but
        // activates complete native DWM shadow on all four sides.
        const MARGINS margins{0, 0, 0, 1};
        DwmExtendFrameIntoClientArea(window_, &margins);
        const int corner = DWMWCP_ROUND;
        DwmSetWindowAttribute(window_, DWMWA_WINDOW_CORNER_PREFERENCE, &corner, sizeof(corner));
        const COLORREF border = active ? RGB(0xC6, 0xD2, 0xE2) : RGB(0xDD, 0xE3, 0xEC);
        DwmSetWindowAttribute(window_, DWMWA_BORDER_COLOR, &border, sizeof(border));
    }
    void FatalWebView(const wchar_t* s) { if (IsWindow(window_)) { MessageBoxW(window_, s, kTitle, MB_OK | MB_ICONERROR); BeginShutdown(); } }
    void SendJson(const std::wstring& j) { if (web_ && navReady_) web_->PostWebMessageAsJson(j.c_str()); }
    void SendStatus() {
        GameSession* s = ActiveSession();
        const std::wstring st = s ? s->statusState : L"loading";
        const std::wstring msg = s ? s->statusMessage : L"正在准备客户端";
        SendJson(L"{\"type\":\"status\",\"state\":" + JsonStr(st) + L",\"message\":" + JsonStr(msg) + L"}");
    }
    void SendWindowState() { SendJson(IsZoomed(window_) ? LR"({"type":"windowState","maximized":true})" : LR"({"type":"windowState","maximized":false})"); }
    void RequestViewport() { SendJson(LR"({"type":"requestViewport"})"); }
    void PostStatus(std::wstring st, std::wstring msg) { PostSessionStatus(ActiveSession(), std::move(st), std::move(msg)); }
    void PostSessionStatus(GameSession* s, std::wstring st, std::wstring msg) {
        if (s) { s->statusState = std::move(st); s->statusMessage = std::move(msg); }
        if (!s || s == ActiveSession()) SendStatus();
    }
    void ReportError(std::wstring msg) { PostStatus(L"error", std::move(msg)); }
    void SendToast(const std::wstring& msg) { SendJson(L"{\"type\":\"toast\",\"message\":" + JsonStr(msg) + L"}"); }
    void SendSidebarAnim(bool active, bool open) { SendJson(L"{\"type\":\"sidebarAnim\",\"active\":" + std::wstring(active ? L"true" : L"false") + L",\"open\":" + std::wstring(open ? L"true" : L"false") + L"}"); }

    void OnEnvironment(HRESULT hr, ICoreWebView2Environment* env) {
        if (closing_ || !IsWindow(window_)) return;
        if (FAILED(hr) || !env) { FatalWebView(L"无法初始化桌面界面。请检查 Microsoft Edge WebView2 Runtime 是否可用。"); return; }
        ComPtr<ICoreWebView2Environment7> env7;
        LPWSTR actual = nullptr;
        const bool ok = SUCCEEDED(env->QueryInterface(IID_PPV_ARGS(env7.GetAddressOf()))) &&
                        SUCCEEDED(env7->get_UserDataFolder(&actual)) && actual &&
                        shell_paths::IsExpectedProfile(actual, state_ / L"webview2");
        if (actual) CoTaskMemFree(actual);
        if (!ok) { FatalWebView(L"桌面界面数据目录与预期不一致，无法继续。"); return; }
        env_ = env;
        auto cb = Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>(
            [wk = weak_from_this()](HRESULT r, ICoreWebView2Controller* c) -> HRESULT {
                if (auto a = wk.lock()) a->OnController(r, c);
                return S_OK;
            });
        if (!cb || FAILED(env_->CreateCoreWebView2Controller(window_, cb.Get()))) FatalWebView(L"无法创建桌面界面。");
    }

    void OnController(HRESULT hr, ICoreWebView2Controller* ctrl) {
        if (closing_ || !IsWindow(window_)) return;
        if (FAILED(hr) || !ctrl) { FatalWebView(L"无法创建桌面界面。"); return; }
        ctrl_ = ctrl;
        ComPtr<ICoreWebView2Controller3> c3;
        if (SUCCEEDED(ctrl_.As(&c3)) && FAILED(c3->put_BoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS))) {
            FatalWebView(L"无法配置桌面界面尺寸。"); return;
        }
        ComPtr<ICoreWebView2Controller2> c2;
        if (SUCCEEDED(ctrl_.As(&c2))) {
            const COREWEBVIEW2_COLOR bg{255, 0xF3, 0xF5, 0xF9};
            c2->put_DefaultBackgroundColor(bg);
        }
        if (FAILED(ctrl_->get_CoreWebView2(web_.GetAddressOf())) || !web_) { FatalWebView(L"无法打开桌面界面。"); return; }
        ComPtr<ICoreWebView2Settings> s;
        ComPtr<ICoreWebView2Settings9> s9;
        if (FAILED(web_->get_Settings(s.GetAddressOf())) || !s ||
            FAILED(s->put_IsScriptEnabled(TRUE)) || FAILED(s->put_IsWebMessageEnabled(TRUE)) ||
            FAILED(s->put_AreDefaultContextMenusEnabled(FALSE)) || FAILED(s->put_AreDevToolsEnabled(FALSE)) ||
            FAILED(s->put_IsStatusBarEnabled(FALSE)) || FAILED(s->put_IsZoomControlEnabled(FALSE)) ||
            FAILED(s.As(&s9)) || FAILED(s9->put_IsNonClientRegionSupportEnabled(TRUE))) {
            FatalWebView(L"无法配置桌面界面。"); return;
        }
        EventRegistrationToken tok{};
        auto onMsg = Callback<ICoreWebView2WebMessageReceivedEventHandler>([wk = weak_from_this()](ICoreWebView2*, ICoreWebView2WebMessageReceivedEventArgs* a) -> HRESULT {
            if (auto app = wk.lock()) app->OnWebMessage(a); return S_OK;
        });
        auto onStart = Callback<ICoreWebView2NavigationStartingEventHandler>([wk = weak_from_this()](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* a) -> HRESULT {
            if (auto app = wk.lock()) app->OnNavigationStarting(a); return S_OK;
        });
        auto onDone = Callback<ICoreWebView2NavigationCompletedEventHandler>([wk = weak_from_this()](ICoreWebView2*, ICoreWebView2NavigationCompletedEventArgs* a) -> HRESULT {
            if (auto app = wk.lock()) app->OnNavigationCompleted(a); return S_OK;
        });
        auto onNew = Callback<ICoreWebView2NewWindowRequestedEventHandler>([](ICoreWebView2*, ICoreWebView2NewWindowRequestedEventArgs* a) -> HRESULT {
            if (a) a->put_Handled(TRUE); return S_OK;
        });
        auto onPerm = Callback<ICoreWebView2PermissionRequestedEventHandler>([](ICoreWebView2*, ICoreWebView2PermissionRequestedEventArgs* a) -> HRESULT {
            if (a) a->put_State(COREWEBVIEW2_PERMISSION_STATE_DENY); return S_OK;
        });
        if (!onMsg || !onStart || !onDone || !onNew || !onPerm ||
            FAILED(web_->add_WebMessageReceived(onMsg.Get(), &tok)) ||
            FAILED(web_->add_NavigationStarting(onStart.Get(), &tok)) ||
            FAILED(web_->add_NavigationCompleted(onDone.Get(), &tok)) ||
            FAILED(web_->add_NewWindowRequested(onNew.Get(), &tok)) ||
            FAILED(web_->add_PermissionRequested(onPerm.Get(), &tok))) {
            FatalWebView(L"无法连接桌面界面。"); return;
        }
        if (!EnsureSessionViewport(1)) { FatalWebView(L"无法创建游戏画面区域。"); return; }
        ResizeWebView();
        const std::wstring html = ResourceText(1003);
        if (html.empty()) { FatalWebView(L"桌面界面资源无效。请重新获取客户端。"); return; }
        nav_.Arm();
        if (FAILED(web_->NavigateToString(html.c_str()))) { nav_.Abort(); FatalWebView(L"无法启动桌面界面加载。"); return; }
        if (IsIconic(window_)) SuspendWebView();
    }

    void OnNavigationStarting(ICoreWebView2NavigationStartingEventArgs* a) {
        const auto d = nav_.Starting(a);
        if (d == ShellNavigationGuard::Decision::Allow) return;
        const bool cancelled = a && SUCCEEDED(a->put_Cancel(TRUE));
        if (!cancelled) nav_.Abort();
        if ((!cancelled || d == ShellNavigationGuard::Decision::RejectInitial) && IsWindow(window_))
            PostMessageW(window_, kInitialNavigationRejected, cancelled ? 0 : 1, 0);
    }

    void OnNavigationCompleted(ICoreWebView2NavigationCompletedEventArgs* a) {
        const auto c = nav_.ClassifyCompletion(a);
        if (c == ShellNavigationGuard::Completion::Other) return;
        if (c == ShellNavigationGuard::Completion::QueryFailed) { nav_.Finish(false); FatalWebView(L"无法确认桌面界面的加载状态。"); return; }
        BOOL ok = FALSE;
        if (FAILED(a->get_IsSuccess(&ok)) || !ok) {
            nav_.Finish(false);
            COREWEBVIEW2_WEB_ERROR_STATUS st{};
            std::wstring txt = L"无法加载桌面界面。";
            if (SUCCEEDED(a->get_WebErrorStatus(&st))) txt += L"\n错误状态：" + std::to_wstring(static_cast<int>(st));
            FatalWebView(txt.c_str()); return;
        }
        nav_.Finish(true);
        navReady_ = true;
        SendStatus(); SendWindowState(); SendState(); RequestViewport();
        if (auto* s = ActiveSession()) MaybeStartSession(*s);
        if (IsIconic(window_)) SuspendWebView();
    }

    void OnWebMessage(ICoreWebView2WebMessageReceivedEventArgs* a) {
        if (!a || closing_ || !nav_.AllowsMessages()) return;
        LPWSTR src = nullptr, raw = nullptr;
        if (FAILED(a->get_Source(&src)) || !src) return;
        const bool okSrc = _wcsicmp(src, L"about:blank") == 0;
        CoTaskMemFree(src);
        if (!okSrc || FAILED(a->TryGetWebMessageAsString(&raw)) || !raw) return;
        const std::wstring msg(raw);
        CoTaskMemFree(raw);
        if (msg.size() > 512) return;
        std::wistringstream in(msg);
        in.imbue(std::locale::classic());
        std::wstring kind;
        in >> kind;
        if (kind == L"viewport") {
            ShellViewport vp;
            if (!ParseShellViewport(in, webBounds_, vp)) return;
            if (SidebarFrozen()) return;
            if (vpReady_ && !IsZoomed(window_) && !vpForceSync_) {
                const RECT& n = vp.rect;
                const RECT& o = vpRect_;
                // 2-physical-pixel dead zone: swallow rounding jitter so the
                // game viewport and child surface never churn a pixel at a time.
                if (std::abs(n.left - o.left) <= 2 && std::abs(n.top - o.top) <= 2 &&
                    std::abs(n.right - o.right) <= 2 && std::abs(n.bottom - o.bottom) <= 2) return;
            }
            vpRect_ = vp.rect; vpReady_ = true; vpForceSync_ = false;
            if (auto* s = ActiveSession()) { LayoutViewport(*s); MaybeStartSession(*s); }
            return;
        }
        if (kind != L"command") return;
        std::wstring cmd;
        if (!(in >> cmd)) return;
        auto noMoreArgs = [&]() { std::wstring extra; return !(in >> extra); };
        if (cmd == L"restart") { if (!noMoreArgs()) return; if (auto* s = ActiveSession()) RestartSession(*s); }
        else if (cmd == L"logs") { if (!noMoreArgs()) return; OpenDir(state_ / L"cache" / L"log", L"日志目录"); }
        else if (cmd == L"licenses") { if (!noMoreArgs()) return; ShowLicenses(); }
        else if (cmd == L"minimize") { if (!noMoreArgs()) return; PostMessageW(window_, WM_SYSCOMMAND, SC_MINIMIZE, 0); }
        else if (cmd == L"maximize") { if (!noMoreArgs()) return; PostMessageW(window_, WM_SYSCOMMAND, IsZoomed(window_) ? SC_RESTORE : SC_MAXIMIZE, 0); }
        else if (cmd == L"close") { if (!noMoreArgs()) return; PostMessageW(window_, WM_CLOSE, 0, 0); }
        else if (cmd == L"openWebsite") {
            if (!noMoreArgs()) return;
            if (reinterpret_cast<INT_PTR>(ShellExecuteW(window_, L"open", L"http://molehero.com/", nullptr, nullptr, SW_SHOWNORMAL)) <= 32)
                MessageBoxW(window_, L"无法打开浏览器，请手动访问：http://molehero.com/", kTitle, MB_OK | MB_ICONINFORMATION);
        }
        else if (cmd == L"fastEscape") {
            if (!noMoreArgs()) return;
            GameSession* s = ActiveSession();
            const auto r = multiServer_.TriggerFastEscape(s ? s->processId : 0, false);
            SendToast(WideFromUtf8(r.message));
        }
        else if (cmd == L"fastEscapeAll") {
            if (!noMoreArgs()) return;
            const auto r = multiServer_.TriggerFastEscape(0, true);
            SendToast(WideFromUtf8(r.message));
        }
        else if (cmd == L"quickTeam") {
            if (!noMoreArgs()) return;
            GameSession* s = ActiveSession();
            const auto r = multiServer_.TriggerQuickTeam(s ? s->processId : 0);
            SendToast(WideFromUtf8(r.message));
        }
        else if (cmd == L"setSidebar") {
            std::wstring arg;
            if (!(in >> arg)) return;
            std::wstring extra;
            if (in >> extra) return;
            if (arg != L"0" && arg != L"1") return;
            SetSidebarOpen(arg == L"1");
        }
        else if (cmd == L"refreshAvatar") {
            int id = activeSessionId_;
            std::wstring token;
            if (in >> token) {
                wchar_t* end = nullptr;
                const long v = wcstol(token.c_str(), &end, 10);
                if (!end || *end || v <= 0) return;
                id = static_cast<int>(v);
                std::wstring extra;
                if (in >> extra) return;
            }
            RefreshAvatar(id);
        }
        else if (cmd == L"addSession") { if (!noMoreArgs()) return; AddSession(); }
        else if (cmd == L"switchSession" || cmd == L"restartSession" || cmd == L"closeSession") {
            int id = 0;
            if (!(in >> id)) return;
            std::wstring extra;
            if (in >> extra) return;
            if (cmd == L"switchSession") ActivateSession(id);
            else if (cmd == L"restartSession") { if (GameSession* s = FindSession(id)) RestartSession(*s); }
            else CloseSessionById(id);
        }
        else if (cmd == L"setOption") {
            std::wstring name, val;
            if (!(in >> name >> val)) return;
            std::wstring extra;
            if (in >> extra) return;
            if (val != L"0" && val != L"1") return;
            ApplyOption(name, val == L"1");
        }
    }

    void OpenDir(const fs::path& dir, const wchar_t* label) {
        std::wstring err;
        if (!EnsureDirectory(dir, err)) { ReportError(err); return; }
        if (reinterpret_cast<INT_PTR>(ShellExecuteW(window_, L"open", dir.c_str(), nullptr, nullptr, SW_SHOWNORMAL)) <= 32)
            MessageBoxW(window_, (std::wstring(label) + L"：\n" + dir.wstring()).c_str(), kTitle, MB_OK | MB_ICONINFORMATION);
    }

    void ShowLicenses() {
        std::wstring err;
        const fs::path d = state_ / L"licenses";
        if (!ExtractResource(1002, d / L"runtime-license.md", kRuntimeLicenseSha, err) ||
            !ExtractResource(1004, d / L"webview2-license.txt", kWebLicenseSha, err) ||
            !ExtractResource(1005, d / L"webview2-notice.txt", kWebNoticeSha, err)) return ReportError(err);
        OpenDir(d, L"许可证目录");
    }

    void ResizeWebView() {
        if (!ctrl_ || IsIconic(window_)) return;
        GetClientRect(window_, &webBounds_);
        if (!IsZoomed(window_)) webBounds_.top += Scale(3);
        if (webBounds_.right <= webBounds_.left || webBounds_.bottom <= webBounds_.top) return;
        ctrl_->put_Bounds(webBounds_);
        SendWindowState();
        if (!SidebarFrozen()) RequestViewport();
    }

    void ResumeWebView() {
        ++suspendGeneration_;
        ComPtr<ICoreWebView2_3> web3;
        if (web_ && SUCCEEDED(web_.As(&web3))) web3->Resume();
        if (ctrl_) ctrl_->put_IsVisible(TRUE);
        webHidden_ = false;
        if (!dpiChanging_) ResizeWebView();
        if (IsIconic(window_)) RequestViewport();
    }

    void SuspendWebView() {
        if (!ctrl_ || !web_ || closing_ || !IsWindow(window_) || !IsIconic(window_)) return;
        if (!webHidden_) {
            if (FAILED(ctrl_->put_IsVisible(FALSE))) return;
            webHidden_ = true;
        }
        if (!navReady_ || suspendPending_) return;
        ComPtr<ICoreWebView2_3> web3;
        if (FAILED(web_.As(&web3))) return;
        auto cb = Callback<ICoreWebView2TrySuspendCompletedHandler>(
            [wk = weak_from_this(), generation = suspendGeneration_](HRESULT, BOOL) -> HRESULT {
                if (auto a = wk.lock()) {
                    a->suspendPending_ = false;
                    if (IsWindow(a->window_)) {
                        if (a->closing_ || !IsIconic(a->window_)) a->ResumeWebView();
                        else if (generation != a->suspendGeneration_) a->SuspendWebView();
                    }
                }
                return S_OK;
            });
        if (!cb) return;
        suspendPending_ = true;
        if (FAILED(web3->TrySuspend(cb.Get()))) suspendPending_ = false;
    }

    bool EnsureSessionViewport(int id) {
        GameSession* s = FindSession(id);
        if (!s) return false;
        if (s->viewport) return true;
        s->viewport = CreateWindowExW(0, L"STATIC", L"", WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                                      0, 0, 1, 1, window_, nullptr, GetModuleHandleW(nullptr), nullptr);
        return s->viewport != nullptr;
    }

    void LayoutViewport(GameSession& s) {
        if (!s.viewport || !vpReady_) return;
        if (!s.process || &s != ActiveSession()) { ShowWindow(s.viewport, SW_HIDE); SetRectEmpty(&s.placedVp); return; }
        if ((!IsWindowVisible(s.viewport) || !EqualRect(&s.placedVp, &vpRect_)) &&
            SetWindowPos(s.viewport, HWND_TOP, vpRect_.left, vpRect_.top, vpRect_.right - vpRect_.left, vpRect_.bottom - vpRect_.top,
                         SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING | SWP_SHOWWINDOW)) {
            s.placedVp = vpRect_;
            if (!s.stopping && !IsIconic(window_)) ResizeChild(s);
        }
    }

    void ResizeChild(GameSession& s) {
        if (!s.child || !IsWindow(s.child) || !s.viewport) return;
        const long vpW = s.placedVp.right - s.placedVp.left, h = s.placedVp.bottom - s.placedVp.top;
        // The visible viewport stays vpW x vpH, but the child surface is
        // widened to the full 1184-wide stage so the right-side original
        // panel renders offscreen inside the clipped viewport.
        const long w = static_cast<long>(std::lround(static_cast<double>(vpW) * 1184.0 / 990.0));
        if (w <= 0 || h <= 0 || (w == s.reqSize.cx && h == s.reqSize.cy)) return;
        if (PostMessageW(s.child, kResizeRuntime, static_cast<WPARAM>(w), static_cast<LPARAM>(h))) s.reqSize = SIZE{w, h};
    }

    void MaybeStartSession(GameSession& s) {
        if (!navReady_ || !vpReady_ || s.launched || s.process || closing_) return;
        s.launched = true;
        StartMovie(s);
    }

    void RestartSession(GameSession& s) {
        if (s.process) { s.restart = true; StopMovie(s, false); }
        else { s.launched = false; MaybeStartSession(s); }
    }

    void StartMovie(GameSession& s) {
        if (s.process || closing_) return;
        if (!EnsureSessionViewport(s.id)) return ReportError(L"无法创建游戏画面区域。");
        const fs::path cache = CacheDirFor(s.id);
        const fs::path saves = SavesDirFor(s.id);
        std::wstring err;
        if (!ValidateMovie(movie_, err) || !SeparateGameAndState(movie_, state_, err) ||
            !SeparateGameAndState(movie_, saves, err)) return ReportError(err);
        PostSessionStatus(&s, L"loading", L"正在准备游戏组件");
        const fs::path rt = state_ / L"runtime" / kRuntimeSha / L"runtime.exe";
        const fs::path cfg = state_ / L"config";
        JoinPrewarm();
        if (!prewarmOk_ && !PrepareRuntime(state_, saves_, err)) return ReportError(err);
        prewarmOk_ = false; // Re-verify on any future manual restart.
        if (!EnsureDirectory(cache / L"log", err) || !EnsureDirectory(saves, err)) return ReportError(err);
        WriteSessionBanner(cache / L"log");

        Handle job(CreateJobObjectW(nullptr, nullptr));
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION lim{};
        lim.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if (!job || !SetInformationJobObject(job.h, JobObjectExtendedLimitInformation, &lim, sizeof(lim))) {
            ReportError(L"无法创建游戏运行环境：" + SystemMessage(GetLastError())); return;
        }
        std::wstring cmd = QuoteArg(rt.wstring()) + L" --no-gui --align top_left --force-align --letterbox off --graphics " + shell_paths::GraphicsBackend() + L" --frame-rate 30 --storage disk --config " + QuoteArg(cfg.wstring()) +
            L" --cache-directory " + QuoteArg(cache.wstring()) + L" --save-directory " + QuoteArg(saves.wstring()) +
            L" --tcp-connections allow --filesystem-access-mode deny " + QuoteArg(movie_.wstring());
        auto env = ChildEnv(s.viewport, cache / L"log" / L"runtime-panic.log", cache / L"panel-strip.rgba");
        if (env.empty()) { ReportError(L"无法准备游戏运行环境。"); return; }
        STARTUPINFOW si{sizeof(si)};
        PROCESS_INFORMATION pi{};
        if (!CreateProcessW(rt.c_str(), cmd.data(), nullptr, nullptr, FALSE, CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                            env.data(), movie_.parent_path().c_str(), &si, &pi)) {
            ReportError(L"无法启动游戏组件：" + SystemMessage(GetLastError())); return;
        }
        Handle proc(pi.hProcess), th(pi.hThread);
        if (!AssignProcessToJobObject(job.h, proc.h)) {
            const DWORD f = GetLastError(); TerminateProcess(proc.h, 1);
            ReportError(L"无法管理游戏组件：" + SystemMessage(f)); return;
        }
        if (ResumeThread(th.h) == static_cast<DWORD>(-1)) {
            const DWORD f = GetLastError(); TerminateJobObject(job.h, 1);
            ReportError(L"无法启动游戏组件：" + SystemMessage(f)); return;
        }
        s.process.reset(proc.release()); s.job.reset(job.release());
        s.processId = pi.dwProcessId; s.child = nullptr; s.reqSize = {}; s.stopping = false;
        auto* wctx = new (std::nothrow) WaitContext{window_, s.id};
        const bool kernelWait = wctx && RegisterWaitForSingleObject(&s.wait, s.process.h, OnProcessWait, wctx, INFINITE, WT_EXECUTEONLYONCE) != FALSE;
        if (!kernelWait) delete wctx;
        s.timerId = kTimerBase + static_cast<UINT_PTR>(s.id);
        // Fast 16ms timer only until child HWND attaches (then stopped: 0 idle wakeups/sec).
        if (!SetTimer(window_, s.timerId, kernelWait ? 16 : 100, nullptr)) {
            UnregisterSessionWait(s); TerminateJobObject(s.job.h, 1); s.process.reset(); s.job.reset();
            ReportError(L"无法监测游戏组件，请重新加载。"); return;
        }
        LayoutViewport(s);
        PostSessionStatus(&s, L"loading", L"正在载入游戏画面　运行时 " + std::wstring(kRuntimeSha, 8));
        SendState();
    }

    void StopMovie(GameSession& s, bool closeAfter) {
        if (closeAfter) BeginShutdown();
        if (closing_ && closeAfter) return;
        if (!s.process) { if (closing_ && NoActiveProcesses() && IsWindow(window_)) DestroyWindow(window_); return; }
        if (!s.stopping) {
            s.stopping = true; s.stopTime = GetTickCount64();
            if (s.child && IsWindow(s.child)) PostMessageW(s.child, WM_CLOSE, 0, 0);
            if (!SetTimer(window_, s.timerId, 50, nullptr)) {
                if (!TerminateJobObject(s.job.h, 1)) TerminateProcess(s.process.h, 1);
                if (WaitForSingleObject(s.process.h, 1000) == WAIT_OBJECT_0) HandleProcessExit(s);
                else if (closing_) DestroyWindow(window_);
                else {
                    UnregisterSessionWait(s); KillTimer(window_, s.timerId); s.job.reset(); s.process.reset(); s.child = nullptr;
                    s.stopping = false; s.restart = false; LayoutViewport(s);
                    ReportError(L"无法监测游戏组件，请重新加载。");
                }
                return;
            }
            PostSessionStatus(&s, L"loading", L"正在关闭游戏画面");
        }
    }

    void HandleProcessExit(GameSession& s) {
        if (!s.process || WaitForSingleObject(s.process.h, 0) != WAIT_OBJECT_0) return;
        DWORD code = 0;
        if (GetExitCodeProcess(s.process.h, &code)) {
            wchar_t exitCode[64];
            swprintf_s(exitCode, L" exit-code-dec=%lu exit-code=0x%08lX", code, code);
            WriteSessionBanner(CacheDirFor(s.id) / L"log", exitCode);
        }
        UnregisterSessionWait(s); KillTimer(window_, s.timerId);
        s.process.reset(); s.job.reset(); s.child = nullptr; s.timerId = 0;
        LayoutViewport(s);
        if (closing_) { if (NoActiveProcesses() && IsWindow(window_)) DestroyWindow(window_); return; }
        if (s.removeOnExit) { RemoveSession(s.id); SendState(); return; }
        const bool wantRestart = s.restart; s.restart = false;
        if (wantRestart) { s.stopping = false; s.launched = false; MaybeStartSession(s); return; }
        if (s.stopping || code == 0) PostSessionStatus(&s, L"stopped", L"游戏画面已关闭");
        else if (code == 101) PostSessionStatus(&s, L"error", L"游戏组件发生异常，可重新加载或查看日志。");
        else PostSessionStatus(&s, L"error", L"游戏组件已退出（代码 " + std::to_wstring(code) + L"），可查看日志。");
        s.stopping = false;
        SendState();
    }

    void OnTimer(GameSession& s) {
        if (!s.process) { KillTimer(window_, s.timerId); return; }
        if (WaitForSingleObject(s.process.h, 0) == WAIT_OBJECT_0) { HandleProcessExit(s); return; }
        if (!s.child) {
            ChildSearch cs{s.processId, s.viewport, nullptr};
            EnumChildWindows(s.viewport, FindRuntimeChild, reinterpret_cast<LPARAM>(&cs));
            if (cs.found) {
                s.child = cs.found;
                if (s.stopping) PostMessageW(s.child, WM_CLOSE, 0, 0);
                else {
                    PostSessionStatus(&s, L"running", L"游戏画面已打开");
                    if (!IsIconic(window_) && &s == ActiveSession()) ResizeChild(s);
                    if (s.wait) KillTimer(window_, s.timerId); // Zero idle polling once attached.
                }
            }
        }
        if (s.stopping && GetTickCount64() - s.stopTime > 1000) TerminateJobObject(s.job.h, 1);
    }

    std::wstring WideFromUtf8(const std::string& s) {
        if (s.empty()) return L"";
        const int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
        if (n <= 0) return L"";
        std::wstring out(static_cast<size_t>(n), L'\0');
        MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), n);
        return out;
    }

    static std::string AvatarSignature(const shell_multiclients::ClientSnapshot& cs) {
        std::string sig = std::to_string(cs.color);
        for (uint32_t v : cs.clothes) { sig += ","; sig += std::to_string(v); }
        sig += "|";
        sig += cs.showerClothInfo;
        return sig;
    }

    void SaveAvatarPngToCache(uint32_t userID, const std::vector<uint8_t>& png) {
        std::wstring err;
        const fs::path dir = state_ / L"cache" / L"avatars-v7";
        if (!EnsureDirectory(dir, err)) return;
        const fs::path path = dir / (std::to_wstring(userID) + L".png");
        const fs::path tmp = dir / (std::to_wstring(userID) + L".png.tmp");
        Handle f(CreateFileW(tmp.c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr));
        if (!f) return;
        DWORD written = 0;
        if (!WriteFile(f.h, png.data(), static_cast<DWORD>(png.size()), &written, nullptr) || written != png.size()) return;
        f.reset();
        if (!MoveFileExW(tmp.c_str(), path.c_str(), MOVEFILE_REPLACE_EXISTING)) DeleteFileW(tmp.c_str());
    }

    std::wstring GetAvatarDataUrl(uint32_t userID) {
        if (!userID) return L"";
        auto hit = avatarDataUrls_.find(userID);
        if (hit != avatarDataUrls_.end()) return hit->second;
        if (avatarDiskChecked_.count(userID)) return L"";
        avatarDiskChecked_.insert(userID);
        const fs::path path = state_ / L"cache" / L"avatars-v7" / (std::to_wstring(userID) + L".png");
        std::ifstream in(path, std::ios::binary | std::ios::ate);
        if (!in) return L"";
        const std::streamoff size = in.tellg();
        if (size <= 0 || size > 2 * 1024 * 1024) return L"";
        std::vector<uint8_t> bytes(static_cast<size_t>(size));
        in.seekg(0, std::ios::beg);
        if (!in.read(reinterpret_cast<char*>(bytes.data()), size)) return L"";
        std::wstring url = L"data:image/png;base64," + WideFromUtf8(Base64Encode(bytes));
        avatarDataUrls_[userID] = url;
        return url;
    }

    void ScheduleAvatarCapture(UINT delayMs, bool resetRetries) {
        if (!window_) return;
        if (resetRetries) avatarCaptureRetries_ = 0;
        if (SetTimer(window_, kAvatarCaptureTimer, delayMs, nullptr)) avatarCapturePending_ = true;
    }

    void RetryAvatarCaptureOrGiveUp() {
        if (avatarCaptureRetries_ < 3) {
            ++avatarCaptureRetries_;
            ScheduleAvatarCapture(1500, false);
        } else {
            avatarCapturePending_ = false;
        }
    }

    void MaybeScheduleAvatarCapture() {
        GameSession* s = ActiveSession();
        if (!s || !s->processId) return;
        const auto snap = multiServer_.GetSnapshot();
        const shell_multiclients::ClientSnapshot* cs = nullptr;
        for (const auto& c : snap.clients) if (c.pid == s->processId) { cs = &c; break; }
        if (!cs || !cs->loggedIn || !cs->userID || cs->loginState != 1) return;
        const bool hasAvatar = !GetAvatarDataUrl(cs->userID).empty();
        const auto itSig = avatarSignatures_.find(cs->userID);
        const std::string sig = AvatarSignature(*cs);
        const bool need = !hasAvatar || itSig == avatarSignatures_.end() || itSig->second != sig;
        if (need && !avatarCapturePending_) ScheduleAvatarCapture(1200, true);
    }

    fs::path StripCapturePathFor(const GameSession& s) const {
        return CacheDirFor(s.id) / L"panel-strip.rgba";
    }

    bool TriggerPanelStripCapture(GameSession& s) {
        if (!s.child || !IsWindow(s.child)) return false;
        DeleteFileW(StripCapturePathFor(s).c_str());
        return PostMessageW(s.child, kCaptureRightStrip, 0, 0) != FALSE;
    }


    void CaptureActiveSessionAvatar() {
        GameSession* s = ActiveSession();
        if (!s || !s->child || !IsWindow(s->child) || !TriggerPanelStripCapture(*s)) {
            RetryAvatarCaptureOrGiveUp();
            return;
        }
        stripCaptureAwaiting_ = true;
        ScheduleAvatarCapture(3000, false);  // watchdog if the reply is lost
    }

    void HandleRightStripCaptured(WPARAM wp, LPARAM lp) {
        stripCaptureAwaiting_ = false;
        KillTimer(window_, kAvatarCaptureTimer);
        avatarCapturePending_ = false;
        if (lp != 1) { RetryAvatarCaptureOrGiveUp(); return; }
        GameSession* s = FindByProcessId(static_cast<DWORD>(wp));
        if (!s) { RetryAvatarCaptureOrGiveUp(); return; }
        std::ifstream in(StripCapturePathFor(*s), std::ios::binary);
        if (!in) { RetryAvatarCaptureOrGiveUp(); return; }
        uint8_t hdr[8] = {};
        if (!in.read(reinterpret_cast<char*>(hdr), sizeof(hdr))) { RetryAvatarCaptureOrGiveUp(); return; }
        const uint32_t w = shell_multiclients::ReadU32LE(hdr);
        const uint32_t h = shell_multiclients::ReadU32LE(hdr + 4);
        if (!w || !h || w > 8192 || h > 8192 || static_cast<uint64_t>(w) * h * 4 > 64ull * 1024 * 1024) {
            RetryAvatarCaptureOrGiveUp();
            return;
        }
        std::vector<uint8_t> rgba(static_cast<size_t>(w) * h * 4);
        if (!in.read(reinterpret_cast<char*>(rgba.data()), static_cast<std::streamsize>(rgba.size()))) {
            RetryAvatarCaptureOrGiveUp();
            return;
        }
        const auto snap = multiServer_.GetSnapshot();
        const shell_multiclients::ClientSnapshot* srcClient = nullptr;
        for (const auto& c : snap.clients) if (c.pid == s->processId) { srcClient = &c; break; }
        if (!srcClient || srcClient->loginState != 1) { RetryAvatarCaptureOrGiveUp(); return; }
        int totalBars = 0;
        for (const auto& c : snap.clients) if (c.panelSlotIndex >= 0) ++totalBars;
        if (totalBars == 0) { RetryAvatarCaptureOrGiveUp(); return; }
        bool anyUpdated = false;
        for (const auto& cs : snap.clients) {
            // The 117 rearrange guarantees panelSlotIndex is the exact
            // mc_bar index in every window panel - use it directly.
            if (!cs.loggedIn || !cs.userID || cs.panelSlotIndex < 0 || cs.loginState != 1) continue;
            std::vector<uint8_t> bgra;
            uint32_t ow = 0, oh = 0;
            if (!shell_avatar::ProcessBarAvatarRgba(rgba.data(), w, h, cs.panelSlotIndex, totalBars, ow, oh, bgra)) continue;
            std::vector<uint8_t> png;
            if (!EncodeRgbaToPng(static_cast<UINT>(ow), static_cast<UINT>(oh), bgra, png)) continue;
            if (cs.pid != s->processId) {
                const auto itOld = avatarSignatures_.find(cs.userID);
                const auto itUrl = avatarDataUrls_.find(cs.userID);
                if (itOld != avatarSignatures_.end() && itOld->second == AvatarSignature(cs) &&
                    itUrl != avatarDataUrls_.end() && !itUrl->second.empty()) continue;
            }
            avatarDataUrls_[cs.userID] = L"data:image/png;base64," + WideFromUtf8(Base64Encode(png));
            avatarSignatures_[cs.userID] = AvatarSignature(cs);
            SaveAvatarPngToCache(cs.userID, png);
            anyUpdated = true;
        }
        if (anyUpdated) {
            avatarCaptureRetries_ = 0;
            SendState();
        } else {
            RetryAvatarCaptureOrGiveUp();
        }
    }
    void SendState() {
        if (!web_ || !navReady_) return;
        const auto snap = multiServer_.GetSnapshot();
        std::wstring j = L"{\"type\":\"state\",\"activeSessionId\":" + std::to_wstring(activeSessionId_);
        j += L",\"sidebarOpen\":" + std::wstring(sidebarOpen_ ? L"true" : L"false");
        j += L",\"socket\":{\"listening\":" + std::wstring(snap.listening ? L"true" : L"false") +
             L",\"ip\":" + JsonStr(WideFromUtf8(snap.ip)) +
             L",\"port\":" + std::to_wstring(snap.port) +
             L",\"connectedCount\":" + std::to_wstring(snap.clients.size()) +
             L",\"error\":" + JsonStr(WideFromUtf8(snap.error)) + L"}";
        j += L",\"options\":{\"syncCrystal\":" + std::wstring(optSyncCrystal_ ? L"true" : L"false") +
             L",\"syncChangeCard\":" + std::wstring(optSyncChangeCard_ ? L"true" : L"false") +
             L",\"bgCpuSave\":" + std::wstring(optBgCpuSave_ ? L"true" : L"false") +
             L",\"alwaysOnTop\":" + std::wstring(optAlwaysOnTop_ ? L"true" : L"false") +
             L",\"muteBgAudio\":" + std::wstring(optMuteBgAudio_ ? L"true" : L"false") + L"}";
        j += L",\"sessions\":[";
        bool first = true;
        for (const auto& sp : sessions_) {
            const GameSession& s = *sp;
            const shell_multiclients::ClientSnapshot* cs = nullptr;
            for (const auto& c : snap.clients) if (c.pid == s.processId) { cs = &c; break; }
            if (!first) j += L",";
            first = false;
            j += L"{\"id\":" + std::to_wstring(s.id) +
                 L",\"active\":" + std::wstring(s.id == activeSessionId_ ? L"true" : L"false") +
                 L",\"pid\":" + std::to_wstring(s.processId) +
                 L",\"status\":" + JsonStr(s.statusState) +
                 L",\"message\":" + JsonStr(s.statusMessage) +
                 L",\"connected\":" + std::wstring(cs ? L"true" : L"false") +
                 L",\"userID\":" + std::to_wstring(cs ? cs->userID : 0) +
                 L",\"nick\":" + JsonStr(cs ? WideFromUtf8(cs->nick) : std::wstring{}) +
                 L",\"level\":" + std::to_wstring(cs ? cs->level : 0) +
                 L",\"loginState\":" + std::to_wstring(cs ? cs->loginState : 0) +
                 L",\"loggedIn\":" + std::wstring(cs && cs->loggedIn ? L"true" : L"false") +
                L",\"color\":" + std::to_wstring(cs ? cs->color : -1) +
                L",\"profession\":" + std::to_wstring(cs ? cs->profession : 0) +
                L",\"clothesCount\":" + std::to_wstring(cs ? cs->clothesCount : 0) + L",\"avatar\":" + JsonStr(cs && cs->userID ? GetAvatarDataUrl(cs->userID) : std::wstring{}) + L"}";
        }
        j += L"]}";
        SendJson(j);
    }

    void AbortSidebarAnim() {
        if (!sidebarAnimRunning_) return;
        KillTimer(window_, kSidebarAnimTimer);
        sidebarAnimRunning_ = false;
        sidebarFreezeUntilMs_ = 0;
        SendSidebarAnim(false, sidebarAnimTargetOpen_);
    }

    void StepSidebarAnim() {
        if (!sidebarAnimRunning_ || !window_) return;
        LARGE_INTEGER now{};
        QueryPerformanceCounter(&now);
        double t = 1.0;
        if (animPerfFreq_.QuadPart > 0) {
            const double elapsedMs = static_cast<double>(now.QuadPart - animStartPerf_.QuadPart) * 1000.0 / static_cast<double>(animPerfFreq_.QuadPart);
            t = std::clamp(elapsedMs / 240.0, 0.0, 1.0);
        }
        const double u = 1.0 - t;
        const double ease = 1.0 - u * u * u * u;
        const int curW = static_cast<int>(std::lround(animStartW_ + (animTargetW_ - animStartW_) * ease));
        const int curX = static_cast<int>(std::lround(animStartX_ + (animTargetX_ - animStartX_) * ease));
        SetWindowPos(window_, nullptr, curX, animY_, curW, animH_, SWP_NOZORDER | SWP_NOACTIVATE);
        if (t >= 1.0) {
            KillTimer(window_, kSidebarAnimTimer);
            sidebarAnimRunning_ = false;
            sidebarFreezeUntilMs_ = GetTickCount64() + 120;
            SendSidebarAnim(false, sidebarAnimTargetOpen_);
            SendState();
        }
    }

    void SetSidebarOpen(bool open) {
        if (sidebarOpen_ == open && !sidebarAnimRunning_) { SendState(); return; }
        sidebarOpen_ = open;
        sidebarAnimTargetOpen_ = open;
        if (!window_ || IsZoomed(window_)) { sidebarFreezeUntilMs_ = 0; SendSidebarAnim(false, open); SendState(); return; }
        RECT wr{};
        if (!GetWindowRect(window_, &wr)) { SendSidebarAnim(false, open); SendState(); return; }
        const int expandedW = Scale(kExpandedClientW) + 2 * FrameX();
        const int collapsedW = expandedW - SidebarDeltaPx();
        int targetW = open ? expandedW : collapsedW;
        const int floorW = collapsedW;
        if (targetW < floorW) targetW = floorW;
        int targetX = wr.left;
        HMONITOR mon = MonitorFromWindow(window_, MONITOR_DEFAULTTONEAREST);
        MONITORINFO mi{sizeof(mi)};
        if (GetMonitorInfoW(mon, &mi)) {
            const int workW = mi.rcWork.right - mi.rcWork.left;
            if (targetW > workW) targetW = workW;
            if (targetX + targetW > mi.rcWork.right) targetX = mi.rcWork.right - targetW;
            if (targetX < mi.rcWork.left) targetX = mi.rcWork.left;
        }
        animStartW_ = wr.right - wr.left;
        animTargetW_ = targetW;
        animStartX_ = wr.left;
        animTargetX_ = targetX;
        animY_ = wr.top;
        animH_ = wr.bottom - wr.top;
        QueryPerformanceCounter(&animStartPerf_);
        QueryPerformanceFrequency(&animPerfFreq_);
        sidebarAnimRunning_ = true;
        sidebarFreezeUntilMs_ = UINT64_MAX;
        SendSidebarAnim(true, open);
        if (!SetTimer(window_, kSidebarAnimTimer, 10, nullptr)) {
            SetWindowPos(window_, nullptr, animTargetX_, animY_, animTargetW_, animH_, SWP_NOZORDER | SWP_NOACTIVATE);
            sidebarAnimRunning_ = false;
            sidebarFreezeUntilMs_ = GetTickCount64() + 120;
            SendSidebarAnim(false, open);
            SendState();
        }
    }

    void ApplyBgCpuState() {
        if (auto* s = ActiveSession()) multiServer_.SetClientActiveState(s->processId, optBgCpuSave_);
    }

    void ApplyAlwaysOnTop() {
        if (window_) SetWindowPos(window_, optAlwaysOnTop_ ? HWND_TOPMOST : HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }

    fs::path LauncherIniPath() const { return state_ / L"config" / L"launcher.ini"; }

    void LoadLauncherOptions() {
        std::ifstream in(LauncherIniPath(), std::ios::binary);
        if (!in) return;
        std::string line;
        while (std::getline(in, line)) {
            const size_t eq = line.find('=');
            if (eq == std::string::npos) continue;
            std::string v = line.substr(eq + 1);
            while (!v.empty() && (v.back() == '\r' || v.back() == ' ')) v.pop_back();
            const bool on = !v.empty() && v[0] == '1';
            const std::string key = line.substr(0, eq);
            if (key == "syncCrystal") optSyncCrystal_ = on;
            else if (key == "syncChangeCard") optSyncChangeCard_ = on;
            else if (key == "bgCpuSave") optBgCpuSave_ = on;
            else if (key == "alwaysOnTop") optAlwaysOnTop_ = on;
            else if (key == "clearedRuffleAccounts") optClearedRuffleAccounts_ = on;
            else if (key == "muteBgAudio") optMuteBgAudio_ = on;
        }
        multiServer_.SetSyncOptions(optSyncCrystal_, optSyncChangeCard_);
    }

    void SaveLauncherOptions() {
        std::wstring err;
        if (!EnsureDirectory(state_ / L"config", err)) return;
        std::ofstream out(LauncherIniPath(), std::ios::binary | std::ios::trunc);
        if (!out) return;
        out << "syncCrystal=" << (optSyncCrystal_ ? 1 : 0) << "\n"
            << "syncChangeCard=" << (optSyncChangeCard_ ? 1 : 0) << "\n"
            << "bgCpuSave=" << (optBgCpuSave_ ? 1 : 0) << "\n"
            << "alwaysOnTop=" << (optAlwaysOnTop_ ? 1 : 0) << "\n"
            << "clearedRuffleAccounts=" << (optClearedRuffleAccounts_ ? 1 : 0) << "\n"
            << "muteBgAudio=" << (optMuteBgAudio_ ? 1 : 0) << "\n";
    }

    void UpdateAudioMuteTimer() {
        if (!window_) return;
        if (optMuteBgAudio_ && sessions_.size() >= 2) SetTimer(window_, kAudioMuteTimer, 700, nullptr);
        else KillTimer(window_, kAudioMuteTimer);
    }

    void SyncSessionAudioMute() {
        std::vector<DWORD> pids;
        for (const auto& sp : sessions_) if (sp->processId) pids.push_back(sp->processId);
        DWORD activePid = 0;
        if (auto* a = ActiveSession()) activePid = a->processId;
        shell_audio::SyncManagedProcessAudioMute(pids, activePid, optMuteBgAudio_);
        UpdateAudioMuteTimer();
    }

    void ApplyOption(const std::wstring& name, bool on) {
        if (name == L"syncCrystal") optSyncCrystal_ = on;
        else if (name == L"syncChangeCard") optSyncChangeCard_ = on;
        else if (name == L"bgCpuSave") optBgCpuSave_ = on;
        else if (name == L"alwaysOnTop") optAlwaysOnTop_ = on;
        else if (name == L"muteBgAudio") optMuteBgAudio_ = on;
        else return;
        multiServer_.SetSyncOptions(optSyncCrystal_, optSyncChangeCard_);
        ApplyAlwaysOnTop();
        if (name == L"bgCpuSave") ApplyBgCpuState();
        if (name == L"muteBgAudio") SyncSessionAudioMute();
        SaveLauncherOptions();
        SendState();
    }

    void StartMultiClientsServer() {
        if (multiStarted_) return;
        multiStarted_ = true;
        multiServer_.onHostAction = [this](const shell_multiclients::HostAction&) {
            if (IsWindow(window_)) PostMessageW(window_, kMultiClientsEvent, 0, 0);
        };
        multiServer_.onStateChanged = [this] {
            if (IsWindow(window_)) PostMessageW(window_, kMultiClientsEvent, 0, 0);
        };
        multiServer_.onTeamFormed = [this](int n) {
            if (IsWindow(window_)) PostMessageW(window_, kMultiClientsEvent, static_cast<WPARAM>(1000 + n), 0);
        };
        multiServer_.SetSyncOptions(optSyncCrystal_, optSyncChangeCard_);
        const auto cfg = shell_multiclients::ReadLocalSocketConfig(movie_.parent_path());
        std::string err;
        multiServer_.SetUsersJsonPath(shell_users::DefaultOriginalUsersJsonPath());
        multiServer_.Start(cfg.ip, cfg.port, err);  // failure surfaces via snapshot.error in the UI; never blocks the game
    }

    void RefreshAvatar(int id) {
        GameSession* s = FindSession(id);
        if (!s) return;
        if (s != ActiveSession()) ActivateSession(id);
        SendToast(L"正在刷新当前头像");
        avatarCaptureRetries_ = 0;
        KillTimer(window_, kAvatarCaptureTimer);
        avatarCapturePending_ = false;
        stripCaptureAwaiting_ = false;
        if (s->child && IsWindow(s->child) && TriggerPanelStripCapture(*s)) {
            stripCaptureAwaiting_ = true;
            ScheduleAvatarCapture(3000, false);
        } else {
            ScheduleAvatarCapture(800, true);
        }
    }
    void ActivateSession(int id) {
        GameSession* s = FindSession(id);
        if (!s) return;
        for (auto& sp : sessions_) if (sp->id != id && sp->viewport) { ShowWindow(sp->viewport, SW_HIDE); SetRectEmpty(&sp->placedVp); }
        activeSessionId_ = id;
        LayoutViewport(*s);
        SendStatus();
        SendState();
        ApplyBgCpuState();
        MaybeScheduleAvatarCapture();
        SyncSessionAudioMute();
    }

    void CycleActiveSession(int dir) {
        if (sessions_.empty()) return;
        int pos = 0;
        for (size_t i = 0; i < sessions_.size(); ++i) if (sessions_[i]->id == activeSessionId_) pos = static_cast<int>(i);
        const int n = static_cast<int>(sessions_.size());
        const int next = ((pos + dir) % n + n) % n;
        ActivateSession(sessions_[static_cast<size_t>(next)]->id);
    }

    void RemoveSession(int id) {
        for (size_t i = 0; i < sessions_.size(); ++i) {
            if (sessions_[i]->id != id) continue;
            GameSession& s = *sessions_[i];
            if (s.timerId) KillTimer(window_, s.timerId);
            UnregisterSessionWait(s);
            if (s.viewport) DestroyWindow(s.viewport);
            sessions_.erase(sessions_.begin() + static_cast<std::ptrdiff_t>(i));
            break;
        }
        if (!FindSession(activeSessionId_) && !sessions_.empty()) {
            activeSessionId_ = sessions_.front()->id;
            if (auto* a = ActiveSession()) LayoutViewport(*a);
        }
        SyncSessionAudioMute();
    }

    void CloseSessionById(int id) {
        if (sessions_.size() <= 1) { SendToast(L"至少保留一个游戏窗口"); return; }
        GameSession* s = FindSession(id);
        if (!s) return;
        if (s->process) {
            s->removeOnExit = true;
            s->restart = false;
            StopMovie(*s, false);
        } else {
            RemoveSession(id);
            SendState();
        }
    }

    void AddSession() {
        if (static_cast<int>(sessions_.size()) >= kMaxSessions) { SendToast(L"最多同时打开 6 个窗口"); return; }
        auto sp = std::make_unique<GameSession>();
        sp->id = nextSessionId_++;
        GameSession* raw = sp.get();
        sessions_.push_back(std::move(sp));
        if (!EnsureSessionViewport(raw->id)) {
            RemoveSession(raw->id);
            ReportError(L"无法创建新的游戏窗口。");
            return;
        }
        ActivateSession(raw->id);
        SyncSessionAudioMute();
        MaybeStartSession(*raw);
        SendState();
    }

    void HandleMultiClientsEvent(WPARAM wp) {
        const auto actions = multiServer_.DrainHostActions();
        for (const auto& a : actions) {
            switch (a.type) {
            case shell_multiclients::HostAction::Type::SwitchToNext: CycleActiveSession(1); break;
            case shell_multiclients::HostAction::Type::SwitchToLast: CycleActiveSession(-1); break;
            case shell_multiclients::HostAction::Type::AddNewClient: AddSession(); break;
            case shell_multiclients::HostAction::Type::CloseTarget:
                if (GameSession* s = FindByProcessId(a.targetPid)) CloseSessionById(s->id);
                break;
            case shell_multiclients::HostAction::Type::ChangeWindow:
                if (GameSession* s = FindByProcessId(a.targetPid)) ActivateSession(s->id);
                break;
            }
        }
        if (wp >= 1000) SendToast(L"已通知 " + std::to_wstring(static_cast<int>(wp) - 1000) + L" 个在线角色入队");
        if (optBgCpuSave_) ApplyBgCpuState();
        MaybeScheduleAvatarCapture();
        SendState();
    }

    void BeginShutdown() {
        if (closing_) return;
        closing_ = true;
        ResumeWebView();
        for (auto& sp : sessions_) {
            sp->restart = false;
            StopMovie(*sp, false);
        }
        if (NoActiveProcesses() && IsWindow(window_)) DestroyWindow(window_);
    }

    LRESULT OnMessage(UINT m, WPARAM wp, LPARAM lp) {
        switch (m) {
        case WM_NCCALCSIZE: {
            // wp == TRUE: lp is NCCALCSIZE_PARAMS*; wp == FALSE: lp is RECT*.
            RECT* rc = wp ? &reinterpret_cast<NCCALCSIZE_PARAMS*>(lp)->rgrc[0] : reinterpret_cast<RECT*>(lp);
            if (rc) {
                if (IsZoomed(window_)) {
                    MONITORINFO mi{sizeof(mi)};
                    if (GetMonitorInfoW(MonitorFromRect(rc, MONITOR_DEFAULTTONEAREST), &mi)) IntersectRect(rc, rc, &mi.rcWork);
                } else {
                    // Keep the native left/right/bottom frame (resize edge +
                    // real DWM shadow); the unchanged top removes the native
                    // title bar so the HTML topbar sits flush at the top.
                    const int fx = FrameX(), fy = FrameY();
                    rc->left += fx;
                    rc->right -= fx;
                    rc->bottom -= fy;
                }
            }
            return 0;
        }
        case WM_NCHITTEST: {
            if (IsZoomed(window_)) return HTCLIENT;
            POINT p{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)}; ScreenToClient(window_, &p);
            RECT r{}; GetClientRect(window_, &r);
            // Only the narrow top band is handled here (the 3 DIP strip
            // above the WebView2 surface needs an explicit resize zone);
            // everything else keeps native left/right/bottom resizing and
            // client hit-testing via DefWindowProcW.
            if (p.y >= 0 && p.y < Scale(3)) {
                const int corner = Scale(12);
                if (p.x >= 0 && p.x < corner) return HTTOPLEFT;
                if (p.x >= r.right - corner && p.x < r.right) return HTTOPRIGHT;
                if (p.x >= 0 && p.x < r.right) return HTTOP;
            }
            return DefWindowProcW(window_, m, wp, lp);
        }
        case WM_SIZE:
            if (wp != SIZE_MINIMIZED && IsZoomed(window_)) AbortSidebarAnim();
            if (wp == SIZE_MAXIMIZED || wp == SIZE_RESTORED) vpForceSync_ = true;
            if (closing_) ResumeWebView();
            else if (wp == SIZE_MINIMIZED || IsIconic(window_)) SuspendWebView();
            else if (webHidden_ || suspendPending_) ResumeWebView();
            else if (!dpiChanging_) ResizeWebView();
            return 0;
        case WM_MOVE: if (ctrl_) ctrl_->NotifyParentWindowPositionChanged(); return 0;
        case WM_GETMINMAXINFO: reinterpret_cast<MINMAXINFO*>(lp)->ptMinTrackSize = POINT{Scale(sidebarOpen_ ? 740 : 520), Scale(460)}; return 0;
        case WM_DPICHANGED: {
            AbortSidebarAnim();
            vpForceSync_ = true;
            const auto* r = reinterpret_cast<RECT*>(lp);
            dpiChanging_ = true;
            SetWindowPos(window_, nullptr, r->left, r->top, r->right - r->left, r->bottom - r->top, SWP_NOZORDER | SWP_NOACTIVATE);
            dpiChanging_ = false;
            ResizeWebView(); return 0;
        }
        case WM_ACTIVATE: ApplyWindowFrame(wp != WA_INACTIVE); break;
        case WM_DWMCOMPOSITIONCHANGED: ApplyWindowFrame(GetActiveWindow() == window_); break;
        case WM_TIMER:
            if (wp == kAvatarCaptureTimer) {
                avatarCapturePending_ = false;
                if (stripCaptureAwaiting_) { stripCaptureAwaiting_ = false; RetryAvatarCaptureOrGiveUp(); }
                else CaptureActiveSessionAvatar();
                return 0;
            }
            if (wp == kSidebarAnimTimer) { StepSidebarAnim(); return 0; }
            if (wp == kAudioMuteTimer) { SyncSessionAudioMute(); return 0; }
            if (GameSession* s = FindByTimer(wp)) { OnTimer(*s); return 0; }
            break;
        case kRightStripCaptured: HandleRightStripCaptured(wp, lp); return 0;
        case kMultiClientsEvent: HandleMultiClientsEvent(wp); return 0;
        case kProcessExited: if (auto* s = FindSession(static_cast<int>(wp))) HandleProcessExit(*s); return 0;
        case kInitialNavigationRejected:
            if (!closing_) FatalWebView(wp ? L"无法阻止桌面界面的意外导航。" : L"无法加载桌面界面：首屏导航未通过校验。");
            return 0;
        case WM_ENTERSIZEMOVE: AbortSidebarAnim(); break;
        case WM_EXITSIZEMOVE: vpForceSync_ = true; break;
        case WM_CLOSE: BeginShutdown(); return 0;
        case WM_DESTROY:
            closing_ = true; multiServer_.Stop(); KillAllSessionTimers(); KillTimer(window_, kAvatarCaptureTimer); KillTimer(window_, kSidebarAnimTimer); KillTimer(window_, kAudioMuteTimer);
            for (auto& sp : sessions_) UnregisterSessionWait(*sp);
            JoinPrewarm();
            if (ctrl_) ctrl_->Close();
            web_.Reset(); ctrl_.Reset(); env_.Reset();
            PostQuitMessage(0); return 0;
        default: break;
        }
        return DefWindowProcW(window_, m, wp, lp);
    }
};
} // namespace

int WINAPI wWinMain(HINSTANCE inst, HINSTANCE, PWSTR, int show) {
    if (!SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2))
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE);
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return 1;
    auto app = std::make_shared<Application>();
    if (!app->Create(inst, show)) { app.reset(); CoUninitialize(); return 1; }
    MSG msg{};
    while (GetMessageW(&msg, nullptr, 0, 0) > 0) { TranslateMessage(&msg); DispatchMessageW(&msg); }
    app.reset(); CoUninitialize();
    return static_cast<int>(msg.wParam);
}
