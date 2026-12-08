// WebView2 desktop shell and embedded native game surface.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <windowsx.h>
#include <bcrypt.h>
#include <shellapi.h>
#include <shlobj.h>
#include <wrl.h>
#include <WebView2.h>

#include <algorithm>
#include <array>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <locale>
#include <memory>
#include <sstream>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "client_embedded.h"
#include "shell_navigation.h"
#include "shell_paths.h"
#include "shell_viewport.h"

namespace fs = std::filesystem;
using Microsoft::WRL::Callback;
using Microsoft::WRL::ComPtr;

namespace {
using shell_paths::EnsureDirectory;
using shell_paths::SeparateGameAndState;

constexpr wchar_t kTitle[] = L"摩尔勇士";
constexpr wchar_t kWindowClass[] = L"MoleHero.WebViewDesktop";
constexpr UINT_PTR kTimer = 1;
constexpr UINT kInitialNavigationRejected = WM_APP + 1;
constexpr UINT kProcessExited = WM_APP + 2;
constexpr UINT kResizeRuntime = WM_APP + 0x431;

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

std::vector<wchar_t> ChildEnv(HWND parent, const fs::path& panicLog) {
    LPWCH blk = GetEnvironmentStringsW();
    if (!blk) return {};
    std::vector<std::wstring> entries;
    constexpr std::wstring_view drop[] = {L"MOLEHERO_PARENT_HWND=", L"MOLEHERO_PANIC_LOG=", L"RUST_LOG="};
    for (const wchar_t* p = blk; *p; p += wcslen(p) + 1) {
        bool skip = false;
        for (auto k : drop) if (_wcsnicmp(p, k.data(), k.size()) == 0) { skip = true; break; }
        if (!skip) entries.emplace_back(p);
    }
    FreeEnvironmentStringsW(blk);
    entries.push_back(L"MOLEHERO_PARENT_HWND=" + std::to_wstring(reinterpret_cast<intptr_t>(parent)));
    entries.push_back(L"MOLEHERO_PANIC_LOG=" + panicLog.wstring());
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

struct ChildSearch { DWORD pid; HWND parent; HWND found; };
BOOL CALLBACK FindRuntimeChild(HWND w, LPARAM lp) {
    auto& s = *reinterpret_cast<ChildSearch*>(lp);
    DWORD pid = 0;
    GetWindowThreadProcessId(w, &pid);
    if (pid == s.pid && GetParent(w) == s.parent) { s.found = w; return FALSE; }
    return TRUE;
}

class Application : public std::enable_shared_from_this<Application> {
public:
    ~Application() { JoinPrewarm(); UnregisterWait(); }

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
                        LoadCursorW(nullptr, IDC_ARROW), reinterpret_cast<HBRUSH>(COLOR_WINDOW + 1), nullptr, kWindowClass, nullptr};
        cls.hIconSm = cls.hIcon;
        if (!RegisterClassExW(&cls)) return false;
        HWND w = CreateWindowExW(0, kWindowClass, kTitle, WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                                 CW_USEDEFAULT, CW_USEDEFAULT, 1160, 860, nullptr, nullptr, inst, this);
        if (!w) return false;
        ShowWindow(w, show);
        UpdateWindow(w);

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
    HWND window_ = nullptr, viewport_ = nullptr, child_ = nullptr;
    fs::path state_, saves_, movie_;
    Handle process_, job_;
    HANDLE wait_ = nullptr;
    DWORD processId_ = 0;
    std::thread prewarm_;
    bool prewarmOk_ = false;
    ShellNavigationGuard nav_;
    bool navReady_ = false, vpReady_ = false, stopping_ = false, closing_ = false, restart_ = false, launched_ = false;
    bool webHidden_ = false, suspendPending_ = false, dpiChanging_ = false;
    unsigned int suspendGeneration_ = 0;
    ULONGLONG stopTime_ = 0;
    RECT vpRect_{}, webBounds_{}, placedVp_{};
    SIZE reqSize_{};
    std::wstring statusState_ = L"loading", statusMsg_ = L"正在准备客户端";
    ComPtr<ICoreWebView2Environment> env_;
    ComPtr<ICoreWebView2Controller> ctrl_;
    ComPtr<ICoreWebView2> web_;

    void JoinPrewarm() { if (prewarm_.joinable()) prewarm_.join(); }
    void UnregisterWait() { if (wait_) { UnregisterWaitEx(wait_, INVALID_HANDLE_VALUE); wait_ = nullptr; } }
    static void CALLBACK OnProcessWait(PVOID p, BOOLEAN) { PostMessageW(static_cast<HWND>(p), kProcessExited, 0, 0); }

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
    void FatalWebView(const wchar_t* s) { if (IsWindow(window_)) { MessageBoxW(window_, s, kTitle, MB_OK | MB_ICONERROR); StopMovie(true); } }
    void SendJson(const std::wstring& j) { if (web_ && navReady_) web_->PostWebMessageAsJson(j.c_str()); }
    void SendStatus() { SendJson(L"{\"type\":\"status\",\"state\":" + JsonStr(statusState_) + L",\"message\":" + JsonStr(statusMsg_) + L"}"); }
    void SendWindowState() { SendJson(IsZoomed(window_) ? LR"({"type":"windowState","maximized":true})" : LR"({"type":"windowState","maximized":false})"); }
    void RequestViewport() { SendJson(LR"({"type":"requestViewport"})"); }
    void PostStatus(std::wstring st, std::wstring msg) { statusState_ = std::move(st); statusMsg_ = std::move(msg); SendStatus(); }
    void ReportError(std::wstring msg) { PostStatus(L"error", std::move(msg)); }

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
        viewport_ = CreateWindowExW(0, L"STATIC", L"", WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | SS_WHITERECT,
                                    0, 0, 1, 1, window_, nullptr, GetModuleHandleW(nullptr), nullptr);
        if (!viewport_) { FatalWebView(L"无法创建游戏画面区域。"); return; }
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
        SendStatus(); SendWindowState(); RequestViewport(); MaybeStart();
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
            vpRect_ = vp.rect; vpReady_ = true; LayoutViewport(); MaybeStart();
        } else if (kind == L"command") {
            std::wstring cmd;
            in >> cmd >> std::ws;
            if (!in.eof()) return;
            if (cmd == L"restart") { if (process_) { restart_ = true; StopMovie(false); } else { launched_ = false; MaybeStart(); } }
            else if (cmd == L"logs") OpenDir(state_ / L"cache" / L"log", L"日志目录");
            else if (cmd == L"licenses") ShowLicenses();
            else if (cmd == L"minimize") PostMessageW(window_, WM_SYSCOMMAND, SC_MINIMIZE, 0);
            else if (cmd == L"maximize") PostMessageW(window_, WM_SYSCOMMAND, IsZoomed(window_) ? SC_RESTORE : SC_MAXIMIZE, 0);
            else if (cmd == L"close") PostMessageW(window_, WM_CLOSE, 0, 0);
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
        if (!IsZoomed(window_)) InflateRect(&webBounds_, -Scale(6), -Scale(6));
        if (webBounds_.right <= webBounds_.left || webBounds_.bottom <= webBounds_.top) return;
        ctrl_->put_Bounds(webBounds_);
        SendWindowState(); RequestViewport();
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

    void LayoutViewport() {
        if (!viewport_ || !vpReady_) return;
        if (!process_) { ShowWindow(viewport_, SW_HIDE); SetRectEmpty(&placedVp_); return; }
        if (!EqualRect(&placedVp_, &vpRect_) &&
            SetWindowPos(viewport_, HWND_TOP, vpRect_.left, vpRect_.top, vpRect_.right - vpRect_.left, vpRect_.bottom - vpRect_.top,
                         SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING | SWP_SHOWWINDOW)) {
            placedVp_ = vpRect_;
            if (!stopping_ && !IsIconic(window_)) ResizeChild();
        }
    }

    void ResizeChild() {
        if (!child_ || !IsWindow(child_) || !viewport_) return;
        const long w = placedVp_.right - placedVp_.left, h = placedVp_.bottom - placedVp_.top;
        if (w <= 0 || h <= 0 || (w == reqSize_.cx && h == reqSize_.cy)) return;
        if (PostMessageW(child_, kResizeRuntime, static_cast<WPARAM>(w), static_cast<LPARAM>(h))) reqSize_ = SIZE{w, h};
    }

    void MaybeStart() {
        if (!navReady_ || !vpReady_ || launched_ || process_ || closing_) return;
        launched_ = true;
        StartMovie();
    }

    void StartMovie() {
        if (process_ || closing_) return;
        std::wstring err;
        if (!ValidateMovie(movie_, err) || !SeparateGameAndState(movie_, state_, err) ||
            !SeparateGameAndState(movie_, saves_, err)) return ReportError(err);
        PostStatus(L"loading", L"正在准备游戏组件");
        const fs::path rt = state_ / L"runtime" / kRuntimeSha / L"runtime.exe";
        const fs::path cfg = state_ / L"config", cache = state_ / L"cache";
        JoinPrewarm();
        if (!prewarmOk_ && !PrepareRuntime(state_, saves_, err)) return ReportError(err);
        prewarmOk_ = false; // Re-verify on any future manual restart.
        WriteSessionBanner(cache / L"log");

        Handle job(CreateJobObjectW(nullptr, nullptr));
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION lim{};
        lim.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if (!job || !SetInformationJobObject(job.h, JobObjectExtendedLimitInformation, &lim, sizeof(lim))) {
            ReportError(L"无法创建游戏运行环境：" + SystemMessage(GetLastError())); return;
        }
        std::wstring cmd = QuoteArg(rt.wstring()) + L" --no-gui --graphics " + shell_paths::GraphicsBackend() + L" --frame-rate 30 --storage disk --config " + QuoteArg(cfg.wstring()) +
            L" --cache-directory " + QuoteArg(cache.wstring()) + L" --save-directory " + QuoteArg(saves_.wstring()) +
            L" --tcp-connections allow --filesystem-access-mode deny " + QuoteArg(movie_.wstring());
        auto env = ChildEnv(viewport_, cache / L"log" / L"runtime-panic.log");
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
        process_.reset(proc.release()); job_.reset(job.release());
        processId_ = pi.dwProcessId; child_ = nullptr; reqSize_ = {}; stopping_ = false;
        const bool kernelWait = RegisterWaitForSingleObject(&wait_, process_.h, OnProcessWait, window_, INFINITE, WT_EXECUTEONLYONCE) != FALSE;
        // Fast 16ms timer only until child HWND attaches (then stopped: 0 idle wakeups/sec).
        if (!SetTimer(window_, kTimer, kernelWait ? 16 : 100, nullptr)) {
            UnregisterWait(); TerminateJobObject(job_.h, 1); process_.reset(); job_.reset();
            ReportError(L"无法监测游戏组件，请重新加载。"); return;
        }
        LayoutViewport();
        PostStatus(L"loading", L"正在载入游戏画面　运行时 " + std::wstring(kRuntimeSha, 8));
    }

    void StopMovie(bool closeAfter) {
        if (closeAfter) { closing_ = true; ResumeWebView(); }
        if (!process_) { if (closing_ && IsWindow(window_)) DestroyWindow(window_); return; }
        if (!stopping_) {
            stopping_ = true; stopTime_ = GetTickCount64();
            if (child_ && IsWindow(child_)) PostMessageW(child_, WM_CLOSE, 0, 0);
            if (!SetTimer(window_, kTimer, 50, nullptr)) {
                if (!TerminateJobObject(job_.h, 1)) TerminateProcess(process_.h, 1);
                if (WaitForSingleObject(process_.h, 1000) == WAIT_OBJECT_0) HandleProcessExit();
                else if (closing_) DestroyWindow(window_);
                else {
                    UnregisterWait(); KillTimer(window_, kTimer); job_.reset(); process_.reset(); child_ = nullptr;
                    stopping_ = false; restart_ = false; LayoutViewport();
                    ReportError(L"无法监测游戏组件，请重新加载。");
                }
                return;
            }
            PostStatus(L"loading", L"正在关闭游戏画面");
        }
    }

    void HandleProcessExit() {
        if (!process_ || WaitForSingleObject(process_.h, 0) != WAIT_OBJECT_0) return;
        DWORD code = 0;
        if (GetExitCodeProcess(process_.h, &code)) {
            wchar_t exitCode[64];
            swprintf_s(exitCode, L" exit-code-dec=%lu exit-code=0x%08lX", code, code);
            WriteSessionBanner(state_ / L"cache" / L"log", exitCode);
        }
        UnregisterWait(); KillTimer(window_, kTimer);
        process_.reset(); job_.reset(); child_ = nullptr;
        LayoutViewport();
        if (closing_) { DestroyWindow(window_); return; }
        const bool wantRestart = restart_; restart_ = false;
        if (wantRestart) { stopping_ = false; launched_ = false; MaybeStart(); return; }
        if (stopping_ || code == 0) PostStatus(L"stopped", L"游戏画面已关闭");
        else if (code == 101) ReportError(L"游戏组件发生异常，可重新加载或查看日志。");
        else ReportError(L"游戏组件已退出（代码 " + std::to_wstring(code) + L"），可查看日志。");
        stopping_ = false;
    }

    void OnTimer() {
        if (!process_) { KillTimer(window_, kTimer); return; }
        if (WaitForSingleObject(process_.h, 0) == WAIT_OBJECT_0) { HandleProcessExit(); return; }
        if (!child_) {
            ChildSearch s{processId_, viewport_, nullptr};
            EnumChildWindows(viewport_, FindRuntimeChild, reinterpret_cast<LPARAM>(&s));
            if (s.found) {
                child_ = s.found;
                if (stopping_) PostMessageW(child_, WM_CLOSE, 0, 0);
                else {
                    PostStatus(L"running", L"游戏画面已打开");
                    if (!IsIconic(window_)) ResizeChild();
                    if (wait_) KillTimer(window_, kTimer); // Zero idle polling once attached.
                }
            }
        }
        if (stopping_ && GetTickCount64() - stopTime_ > 1000) TerminateJobObject(job_.h, 1);
    }

    LRESULT OnMessage(UINT m, WPARAM wp, LPARAM lp) {
        switch (m) {
        case WM_NCCALCSIZE:
            if (wp && IsZoomed(window_)) {
                auto* b = reinterpret_cast<NCCALCSIZE_PARAMS*>(lp);
                MONITORINFO mi{sizeof(mi)};
                if (GetMonitorInfoW(MonitorFromRect(&b->rgrc[0], MONITOR_DEFAULTTONEAREST), &mi)) IntersectRect(&b->rgrc[0], &b->rgrc[0], &mi.rcWork);
            }
            return 0;
        case WM_NCHITTEST: {
            if (IsZoomed(window_)) return HTCLIENT;
            POINT p{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)}; ScreenToClient(window_, &p);
            RECT r{}; GetClientRect(window_, &r);
            const int b = Scale(6);
            const bool l = p.x < b, rt = p.x >= r.right - b;
            if (p.y < b) return l ? HTTOPLEFT : rt ? HTTOPRIGHT : HTTOP;
            if (p.y >= r.bottom - b) return l ? HTBOTTOMLEFT : rt ? HTBOTTOMRIGHT : HTBOTTOM;
            return l ? HTLEFT : rt ? HTRIGHT : HTCLIENT;
        }
        case WM_SIZE:
            if (closing_) ResumeWebView();
            else if (wp == SIZE_MINIMIZED || IsIconic(window_)) SuspendWebView();
            else if (webHidden_ || suspendPending_) ResumeWebView();
            else if (!dpiChanging_) ResizeWebView();
            return 0;
        case WM_MOVE: if (ctrl_) ctrl_->NotifyParentWindowPositionChanged(); return 0;
        case WM_GETMINMAXINFO: reinterpret_cast<MINMAXINFO*>(lp)->ptMinTrackSize = POINT{Scale(650), Scale(560)}; return 0;
        case WM_DPICHANGED: {
            const auto* r = reinterpret_cast<RECT*>(lp);
            dpiChanging_ = true;
            SetWindowPos(window_, nullptr, r->left, r->top, r->right - r->left, r->bottom - r->top, SWP_NOZORDER | SWP_NOACTIVATE);
            dpiChanging_ = false;
            ResizeWebView(); return 0;
        }
        case WM_TIMER: if (wp == kTimer) { OnTimer(); return 0; } break;
        case kProcessExited: HandleProcessExit(); return 0;
        case kInitialNavigationRejected:
            if (!closing_) FatalWebView(wp ? L"无法阻止桌面界面的意外导航。" : L"无法加载桌面界面：首屏导航未通过校验。");
            return 0;
        case WM_CLOSE: restart_ = false; StopMovie(true); return 0;
        case WM_DESTROY:
            closing_ = true; UnregisterWait(); JoinPrewarm();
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
