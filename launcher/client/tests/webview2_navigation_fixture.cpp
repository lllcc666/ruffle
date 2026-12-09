#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <wrl.h>
#include <WebView2.h>
#include <WebView2EnvironmentOptions.h>
#include "../shell_navigation.h"
#include "../shell_paths.h"
#include "../shell_viewport.h"
#include <cmath>
#include <cwchar>
#include <locale>
#include <sstream>
#include <string>
#include <vector>

using namespace Microsoft::WRL;

namespace {
HWND hwnd_ = nullptr;
ComPtr<ICoreWebView2Environment> env_;
ComPtr<ICoreWebView2Controller> ctrl_;
ComPtr<ICoreWebView2> view_;
ShellNavigationGuard guard_;
std::wstring logPath_, profilePath_;
bool completed_ = false, gotVp_ = false, secReq_ = false, secRej_ = false, secDone_ = false;
bool gotPostRejVp_ = false, gotWide_ = false, gotTall_ = false, gotCaption_ = false;
bool gotDefault_ = false, defaultRequested_ = false;
unsigned cmds_ = 0;
UINT64 rejId_ = 0;

void Log(const std::wstring& s) {
    HANDLE f = CreateFileW(logPath_.c_str(), FILE_APPEND_DATA, FILE_SHARE_READ, nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) return;
    const std::wstring line = s + L"\n";
    DWORD w = 0;
    WriteFile(f, line.data(), static_cast<DWORD>(line.size() * sizeof(wchar_t)), &w, nullptr);
    CloseHandle(f);
}

std::wstring UriKind(const wchar_t* u) {
    if (!u) return L"null";
    if (!_wcsicmp(u, L"about:blank")) return L"about:blank";
    if (!_wcsnicmp(u, L"data:", 5)) {
        const wchar_t* c = wcschr(u, L',');
        const size_t n = c ? static_cast<size_t>(c - u) : 0;
        return (n && n <= 80 ? std::wstring(u, n) : L"data: (metadata omitted)") + L" (characters=" + std::to_wstring(wcslen(u)) + L")";
    }
    return L"other scheme (characters=" + std::to_wstring(wcslen(u)) + L")";
}

LRESULT CALLBACK WndProc(HWND w, UINT m, WPARAM wp, LPARAM lp) {
    if (m == WM_TIMER) { Log(L"timeout"); PostQuitMessage(4); return 0; }
    return DefWindowProcW(w, m, wp, lp);
}

void MaybeDone() {
    if (completed_ && gotVp_ && !secReq_) {
        secReq_ = true;
        const HRESULT hr = view_->Navigate(L"data:text/html,blocked");
        Log(L"attempt second data navigation hr=" + std::to_wstring(static_cast<long>(hr)));
        if (FAILED(hr)) PostQuitMessage(2);
    }
    if (completed_ && gotVp_ && secRej_ && secDone_ && gotPostRejVp_ && gotWide_ && gotTall_ && gotCaption_ && gotDefault_ && cmds_ == 7) {
        Log(L"PASS"); PostQuitMessage(0);
    }
}

bool VerifyViewportBoundaries() {
    const RECT b{10, 20, 210, 220}, bad{10, 20, 9, 220}, exp{26, 52, 126, 152};
    auto p = [](const wchar_t* t, const RECT& r, ShellViewport& v) {
        std::wistringstream in(t); in.imbue(std::locale::classic()); return ParseShellViewport(in, r, v);
    };
    ShellViewport v;
    return p(L"16 32 100 100 1", b, v) && EqualRect(&v.rect, &exp) &&
           p(L"0 0 32 32 0.5", b, v) && p(L"0 0 16 16 8", b, v) &&
           !p(L"0 0 16 16 8.001", b, v) && !p(L"0 0 16 16 0.49", b, v) &&
           !p(L"-1 0 16 16 1", b, v) && !p(L"0 0 15.99 16 1", b, v) &&
           !p(L"10001 0 16 16 1", b, v) && !p(L"0 0 16 16 1 extra", b, v) &&
           !p(L"0 0 nan 16 1", b, v) && !p(L"0 0 16 16 1", bad, v) && !p(L"195 0 16 16 1", b, v);
}

bool ValidateViewport(const wchar_t* t, bool& fillsWidth) {
    if (!t || wcslen(t) > 512) return false;
    std::wistringstream in{std::wstring(t)}; in.imbue(std::locale::classic());
    std::wstring kind; in >> kind;
    RECT cr{}; ShellViewport v;
    if (kind != L"viewport" || !GetClientRect(hwnd_, &cr) || !ParseShellViewport(in, cr, v)) return false;
    const bool ok = std::abs(v.width - v.height * 990.0 / 560.0) < 0.1;
    fillsWidth = std::abs(v.x - 10.0) < 0.5;
    Log(L"viewport x=" + std::to_wstring(v.x) + L" y=" + std::to_wstring(v.y) + L" width=" + std::to_wstring(v.width) +
        L" height=" + std::to_wstring(v.height) + L" dpr=" + std::to_wstring(v.dpr) + L" valid=" + std::to_wstring(ok));
    return ok;
}

bool ValidateDefaultViewport(const wchar_t* t) {
    if (!t || wcslen(t) > 512) return false;
    std::wistringstream in{std::wstring(t)}; in.imbue(std::locale::classic());
    std::wstring kind; in >> kind;
    const RECT bounds{0, 0, 1264, 618};
    ShellViewport v;
    if (kind != L"viewport" || !ParseShellViewport(in, bounds, v)) return false;
    const bool ok = std::abs(v.width - 990.0) < 0.5 && std::abs(v.height - 560.0) < 0.5 && std::abs(v.x - 10.0) < 0.5 && std::abs(v.y - 48.0) < 0.5;
    Log(L"default viewport width=" + std::to_wstring(v.width) + L" height=" + std::to_wstring(v.height) + L" valid=" + std::to_wstring(ok));
    return ok;
}

std::wstring ReadRealHtml() {
    HANDLE f = CreateFileW(L"launcher\\client\\ui\\index.html", GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) return {};
    LARGE_INTEGER sz{}; DWORD rd = 0;
    const bool okSz = GetFileSizeEx(f, &sz) && sz.QuadPart > 0 && sz.QuadPart <= 1000000;
    std::string bytes(okSz ? static_cast<size_t>(sz.QuadPart) : 0, '\0');
    const bool okRd = okSz && ReadFile(f, bytes.data(), static_cast<DWORD>(bytes.size()), &rd, nullptr) && rd == bytes.size();
    CloseHandle(f);
    if (!okRd) return {};
    const int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes.data(), static_cast<int>(bytes.size()), nullptr, 0);
    std::wstring r(n > 0 ? static_cast<size_t>(n) : 0, L'\0');
    return n > 0 && MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes.data(), static_cast<int>(bytes.size()), r.data(), n) ? r : std::wstring{};
}

bool PrepareOutput() {
    int argc = 0; LPWSTR* argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    if (!argv || argc != 2 || !argv[1][0]) { if (argv) LocalFree(argv); return false; }
    const DWORD need = GetFullPathNameW(argv[1], 0, nullptr, nullptr);
    std::vector<wchar_t> abs(need);
    const DWORD len = need ? GetFullPathNameW(argv[1], need, abs.data(), nullptr) : 0;
    LocalFree(argv);
    if (!len || len >= need) return false;
    const std::wstring out(abs.data(), len);
    if (!CreateDirectoryW(out.c_str(), nullptr)) return false;
    logPath_ = out + L"\\fixture.log"; profilePath_ = out + L"\\profile";
    HANDLE f = CreateFileW(logPath_.c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) return false;
    CloseHandle(f);
    return SetEnvironmentVariableW(L"WEBVIEW2_USER_DATA_FOLDER", profilePath_.c_str()) &&
           SetEnvironmentVariableW(L"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
               L"--disable-background-networking --disable-component-update --disable-sync --no-first-run --no-pings");
}

bool IsFixtureProfile(ICoreWebView2Environment* e) {
    ComPtr<ICoreWebView2Environment7> e7; LPWSTR act = nullptr;
    const bool ok = SUCCEEDED(e->QueryInterface(IID_PPV_ARGS(e7.GetAddressOf()))) &&
                    SUCCEEDED(e7->get_UserDataFolder(&act)) && act && shell_paths::IsExpectedProfile(act, profilePath_);
    if (act) CoTaskMemFree(act);
    return ok;
}
} // namespace

int WINAPI wWinMain(HINSTANCE inst, HINSTANCE, PWSTR, int) {
    if (!PrepareOutput()) return 2;
    Log(L"mode=production-navigation-guard-real-ui-and-viewport");
    if (!VerifyViewportBoundaries()) { Log(L"viewport boundary check failed"); return 3; }
    Log(L"viewport boundary checks passed");
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return 2;
    WNDCLASSW wc{}; wc.hInstance = inst; wc.lpfnWndProc = WndProc; wc.lpszClassName = L"MoleHero.NavFixture";
    RegisterClassW(&wc);
    hwnd_ = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, wc.lpszClassName, L"", WS_POPUP, -32000, -32000, 1200, 480, nullptr, nullptr, inst, nullptr);
    if (!hwnd_) { CoUninitialize(); return 2; }
    ShowWindow(hwnd_, SW_HIDE); ShowWindow(hwnd_, SW_SHOWNOACTIVATE);
    if (!SetTimer(hwnd_, 1, 25000, nullptr)) { DestroyWindow(hwnd_); CoUninitialize(); return 2; }

    auto opts = Make<CoreWebView2EnvironmentOptions>();
    opts->put_AdditionalBrowserArguments(L"--disable-background-networking --disable-component-update --disable-sync --no-first-run --no-pings");
    auto ready = Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>([](HRESULT hr, ICoreWebView2Environment* env) -> HRESULT {
        if (FAILED(hr) || !env || !IsFixtureProfile(env)) { Log(L"environment or fixture profile error"); PostQuitMessage(2); return S_OK; }
        env_ = env; Log(L"isolated fixture profile verified");
        auto created = Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>([](HRESULT hr2, ICoreWebView2Controller* c) -> HRESULT {
            ComPtr<ICoreWebView2Settings> s; ComPtr<ICoreWebView2Settings9> s9;
            if (FAILED(hr2) || !c || FAILED(c->get_CoreWebView2(view_.GetAddressOf())) || !view_ ||
                FAILED(view_->get_Settings(s.GetAddressOf())) || FAILED(s.As(&s9)) || FAILED(s9->put_IsNonClientRegionSupportEnabled(TRUE))) {
                PostQuitMessage(2); return S_OK;
            }
            ctrl_ = c; ctrl_->put_Bounds(RECT{0, 0, 1200, 480});
            EventRegistrationToken tok{};
            auto onStart = Callback<ICoreWebView2NavigationStartingEventHandler>([](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* a) -> HRESULT {
                LPWSTR u = nullptr; BOOL usr = FALSE, redir = FALSE; UINT64 id = 0;
                a->get_Uri(&u); a->get_IsUserInitiated(&usr); a->get_IsRedirected(&redir); a->get_NavigationId(&id);
                const auto d = guard_.Starting(a); const bool ok = d == ShellNavigationGuard::Decision::Allow;
                Log(L"start id=" + std::to_wstring(id) + L" uri=" + UriKind(u) + L" allowed=" + std::to_wstring(ok));
                if (u) CoTaskMemFree(u);
                if (secReq_) {
                    if (d != ShellNavigationGuard::Decision::Reject) { a->put_Cancel(TRUE); PostQuitMessage(3); return S_OK; }
                    secRej_ = true; rejId_ = id;
                } else if (!ok) { a->put_Cancel(TRUE); PostQuitMessage(3); return S_OK; }
                if (!ok && FAILED(a->put_Cancel(TRUE))) PostQuitMessage(2);
                return S_OK;
            });
            auto onDone = Callback<ICoreWebView2NavigationCompletedEventHandler>([](ICoreWebView2* snd, ICoreWebView2NavigationCompletedEventArgs* a) -> HRESULT {
                BOOL ok = FALSE; UINT64 id = 0; LPWSTR src = nullptr;
                if (FAILED(a->get_NavigationId(&id)) || FAILED(a->get_IsSuccess(&ok))) { PostQuitMessage(2); return S_OK; }
                snd->get_Source(&src); const bool blank = src && !_wcsicmp(src, L"about:blank");
                if (src) CoTaskMemFree(src);
                const auto cl = guard_.ClassifyCompletion(a);
                if (cl == ShellNavigationGuard::Completion::QueryFailed || !blank) { PostQuitMessage(3); return S_OK; }
                if (cl == ShellNavigationGuard::Completion::Initial) {
                    completed_ = true; guard_.Finish(ok != FALSE);
                    if (!ok) { PostQuitMessage(3); return S_OK; }
                    if (FAILED(snd->PostWebMessageAsJson(LR"({"type":"windowState","maximized":true})"))) { PostQuitMessage(2); return S_OK; }
                } else {
                    if (!secRej_ || id != rejId_ || ok) { PostQuitMessage(3); return S_OK; }
                    secDone_ = true;
                }
                if (FAILED(snd->PostWebMessageAsJson(LR"({"type":"requestViewport"})"))) { PostQuitMessage(2); return S_OK; }
                MaybeDone(); return S_OK;
            });
            auto onMsg = Callback<ICoreWebView2WebMessageReceivedEventHandler>([](ICoreWebView2*, ICoreWebView2WebMessageReceivedEventArgs* a) -> HRESULT {
                LPWSTR src = nullptr, txt = nullptr; a->get_Source(&src);
                const bool trusted = src && !_wcsicmp(src, L"about:blank") && guard_.AllowsMessages();
                const std::wstring msg = trusted && SUCCEEDED(a->TryGetWebMessageAsString(&txt)) && txt ? txt : L"";
                if (txt) CoTaskMemFree(txt);
                if (src) CoTaskMemFree(src);
                if (msg == L"command minimize") cmds_ |= 1;
                if (msg == L"command maximize") cmds_ |= 2;
                if (msg == L"command close") cmds_ |= 4;
                bool fillsW = false;
                if (msg.starts_with(L"viewport ") && ValidateViewport(msg.c_str(), fillsW)) {
                    gotVp_ = true;
                    if (!secDone_ && !fillsW) gotWide_ = true;
                    if (secDone_ && !gotPostRejVp_) {
                        gotPostRejVp_ = true;
                        const RECT tall{0, 0, 600, 800};
                        if (!SetWindowPos(hwnd_, nullptr, 0, 0, 600, 800, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) || FAILED(ctrl_->put_Bounds(tall))) {
                            PostQuitMessage(2); return S_OK;
                        }
                        auto done = Callback<ICoreWebView2ExecuteScriptCompletedHandler>([](HRESULT r, LPCWSTR val) -> HRESULT {
                            if (FAILED(r) || !val || wcscmp(val, L"true") != 0) { Log(L"caption styles or restore state failed"); PostQuitMessage(3); }
                            else {
                                gotCaption_ = true;
                                defaultRequested_ = true;
                                const RECT def{0, 0, 1264, 618};
                                if (FAILED(ctrl_->put_Bounds(def)) || FAILED(view_->PostWebMessageAsJson(LR"({"type":"requestViewport"})"))) { PostQuitMessage(2); return S_OK; }
                                MaybeDone();
                            }
                            return S_OK;
                        });
                        constexpr wchar_t js[] = LR"JS((()=>{const b=document.querySelector('.topbar'),c=[...document.querySelectorAll('.caption-button')],r=e=>getComputedStyle(e).getPropertyValue('app-region')||getComputedStyle(e).getPropertyValue('-webkit-app-region');if(r(b)!=='drag'||r(c[0].parentElement)!=='no-drag'||c.length!==3||c[1].getAttribute('aria-label')!=='还原')return false;if(document.querySelector('[data-command="logs"]')||document.querySelector('[data-command="licenses"]'))return false;if(b.textContent.indexOf('990')>=0)return false;if(!document.querySelector('.side-panel')||!document.querySelector('.side-slot')||!document.querySelector('.seg-thumb'))return false;if(!document.querySelector('.topbar [data-command="fastEscape"]')||!document.querySelector('.topbar [data-command="quickTeam"]')||!document.querySelector('.topbar [data-command="openWebsite"]'))return false;c.forEach(x=>x.click());return true;})())JS";
                        if (!done || FAILED(view_->ExecuteScript(js, done.Get()))) PostQuitMessage(2);
                    } else if (gotPostRejVp_ && fillsW) gotTall_ = true;
                    if (defaultRequested_ && !gotDefault_ && ValidateDefaultViewport(msg.c_str())) gotDefault_ = true;
                }
                MaybeDone(); return S_OK;
            });
            const std::wstring html = ReadRealHtml();
            if (!onStart || !onDone || !onMsg || html.empty() ||
                FAILED(view_->add_NavigationStarting(onStart.Get(), &tok)) ||
                FAILED(view_->add_NavigationCompleted(onDone.Get(), &tok)) ||
                FAILED(view_->add_WebMessageReceived(onMsg.Get(), &tok))) { PostQuitMessage(2); return S_OK; }
            guard_.Arm();
            if (FAILED(view_->NavigateToString(html.c_str()))) { guard_.Abort(); PostQuitMessage(2); }
            return S_OK;
        });
        if (FAILED(env_->CreateCoreWebView2Controller(hwnd_, created.Get()))) PostQuitMessage(2);
        return S_OK;
    });
    if (FAILED(CreateCoreWebView2EnvironmentWithOptions(nullptr, profilePath_.c_str(), opts.Get(), ready.Get()))) {
        DestroyWindow(hwnd_); CoUninitialize(); return 2;
    }
    MSG msg{}; BOOL next = 0;
    while ((next = GetMessageW(&msg, nullptr, 0, 0)) > 0) { TranslateMessage(&msg); DispatchMessageW(&msg); }
    const int rc = next < 0 ? 2 : static_cast<int>(msg.wParam);
    if (ctrl_) ctrl_->Close();
    view_.Reset(); ctrl_.Reset(); env_.Reset();
    DestroyWindow(hwnd_); CoUninitialize();
    return rc;
}
