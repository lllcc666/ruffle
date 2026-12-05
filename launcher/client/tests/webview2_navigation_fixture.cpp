#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <wrl.h>
#include <WebView2.h>
#include <WebView2EnvironmentOptions.h>

#include "../shell_navigation.h"

#include <algorithm>
#include <cmath>
#include <cwchar>
#include <locale>
#include <sstream>
#include <string>
#include <vector>

using namespace Microsoft::WRL;

namespace {
HWND window_handle = nullptr;
ComPtr<ICoreWebView2Environment> environment;
ComPtr<ICoreWebView2Controller> controller;
ComPtr<ICoreWebView2> view;
ShellNavigationGuard guard;
std::wstring log_path;
std::wstring profile_path;
bool completed = false;
bool got_viewport = false;
bool second_requested = false;
bool second_rejected = false;
bool second_completed = false;
bool got_post_rejection_viewport = false;
bool got_wide_viewport = false;
bool got_tall_viewport = false;
bool got_caption_styles = false;
unsigned window_commands = 0;
UINT64 rejected_id = 0;

void Log(const std::wstring& line) {
    HANDLE file = CreateFileW(log_path.c_str(), FILE_APPEND_DATA, FILE_SHARE_READ, nullptr,
                              OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) return;
    DWORD written = 0;
    WriteFile(file, line.data(), static_cast<DWORD>(line.size() * sizeof(wchar_t)), &written, nullptr);
    constexpr wchar_t newline = L'\n';
    WriteFile(file, &newline, sizeof(newline), &written, nullptr);
    CloseHandle(file);
}

std::wstring UriKind(const wchar_t* uri) {
    if (!uri) return L"null";
    if (!_wcsicmp(uri, L"about:blank")) return L"about:blank";
    if (!_wcsnicmp(uri, L"data:", 5)) {
        const wchar_t* comma = wcschr(uri, L',');
        const size_t prefix_size = comma ? static_cast<size_t>(comma - uri) : 0;
        const std::wstring metadata = prefix_size && prefix_size <= 80
            ? std::wstring(uri, prefix_size) : L"data: (metadata omitted)";
        return metadata + L" (characters=" + std::to_wstring(wcslen(uri)) + L")";
    }
    return L"other scheme (characters=" + std::to_wstring(wcslen(uri)) + L")";
}

LRESULT CALLBACK WindowProc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam) {
    if (message == WM_TIMER) {
        Log(L"timeout");
        PostQuitMessage(4);
        return 0;
    }
    return DefWindowProcW(hwnd, message, wparam, lparam);
}

void MaybeDone() {
    if (completed && got_viewport && !second_requested) {
        second_requested = true;
        const HRESULT result = view->Navigate(L"data:text/html,blocked");
        Log(L"attempt second data navigation hr=" + std::to_wstring(static_cast<long>(result)));
        if (FAILED(result)) PostQuitMessage(2);
    }
    if (completed && got_viewport && second_rejected && second_completed && got_post_rejection_viewport &&
        got_wide_viewport && got_tall_viewport && got_caption_styles && window_commands == 7) {
        Log(L"PASS");
        PostQuitMessage(0);
    }
}

// Mirrors the host's private viewport parser and bounds checks. This tests the
// real page's message against those rules, not the host method itself.
bool ValidateViewport(const wchar_t* text, bool& fills_width) {
    if (!text || wcslen(text) > 512) return false;
    std::wistringstream input{std::wstring(text)};
    input.imbue(std::locale::classic());
    std::wstring message_kind;
    input >> message_kind;
    double x = 0, y = 0, width = 0, height = 0, dpr = 0;
    if (message_kind != L"viewport" || !(input >> x >> y >> width >> height >> dpr)) return false;
    input >> std::ws;
    if (!input.eof() || !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(width) ||
        !std::isfinite(height) || !std::isfinite(dpr) || x < 0 || y < 0 || width < 16 || height < 16 ||
        dpr < 0.5 || dpr > 8 || x > 10000 || y > 10000 || width > 10000 || height > 10000) return false;

    RECT client{};
    GetClientRect(window_handle, &client);
    const auto coordinate = [](double value) { return static_cast<LONG>(std::lround(value)); };
    const LONG left = std::clamp(coordinate(x * dpr), 0L, client.right);
    const LONG top = std::clamp(coordinate(y * dpr), 0L, client.bottom);
    const LONG right = std::clamp(coordinate((x + width) * dpr), left, client.right);
    const LONG bottom = std::clamp(coordinate((y + height) * dpr), top, client.bottom);
    const bool stage_aspect = std::abs(width - height * 990.0 / 560.0) < 0.1;
    fills_width = std::abs(x - 11.0) < 0.1;
    const bool valid = right - left >= 16 && bottom - top >= 16 && stage_aspect;
    Log(L"viewport x=" + std::to_wstring(x) + L" y=" + std::to_wstring(y) +
        L" width=" + std::to_wstring(width) + L" height=" + std::to_wstring(height) +
        L" dpr=" + std::to_wstring(dpr) + L" rect=" + std::to_wstring(left) + L"," +
        std::to_wstring(top) + L"," + std::to_wstring(right) + L"," + std::to_wstring(bottom) +
        L" valid=" + std::to_wstring(valid));
    return valid;
}

std::wstring ReadRealHtml() {
    HANDLE file = CreateFileW(L"launcher\\client\\ui\\index.html", GENERIC_READ, FILE_SHARE_READ, nullptr,
                              OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) return {};
    LARGE_INTEGER size{};
    if (!GetFileSizeEx(file, &size) || size.QuadPart <= 0 || size.QuadPart > 1000000) {
        CloseHandle(file);
        return {};
    }
    std::string bytes(static_cast<size_t>(size.QuadPart), '\0');
    DWORD count = 0;
    if (!ReadFile(file, bytes.data(), static_cast<DWORD>(bytes.size()), &count, nullptr) || count != bytes.size()) {
        CloseHandle(file);
        return {};
    }
    CloseHandle(file);
    const int size_wide = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes.data(),
                                               static_cast<int>(bytes.size()), nullptr, 0);
    if (!size_wide) return {};
    std::wstring result(static_cast<size_t>(size_wide), L'\0');
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes.data(),
                             static_cast<int>(bytes.size()), result.data(), size_wide)) return {};
    return result;
}

bool PrepareOutput() {
    int argc = 0;
    LPWSTR* argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    if (!argv || argc != 2 || !argv[1][0]) {
        if (argv) LocalFree(argv);
        return false;
    }
    const DWORD needed = GetFullPathNameW(argv[1], 0, nullptr, nullptr);
    if (!needed) { LocalFree(argv); return false; }
    std::vector<wchar_t> absolute(needed);
    const DWORD length = GetFullPathNameW(argv[1], needed, absolute.data(), nullptr);
    LocalFree(argv);
    if (!length || length >= needed) return false;
    const std::wstring output(absolute.data(), length);
    // CreateDirectory fails if the target already exists: never reuse a profile or log.
    if (!CreateDirectoryW(output.c_str(), nullptr)) return false;
    log_path = output + L"\\fixture.log";
    profile_path = output + L"\\profile";
    HANDLE file = CreateFileW(log_path.c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr,
                              CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) return false;
    CloseHandle(file);
    // WebView2 environment overrides are process-local and cannot redirect the
    // fixture into the user's normal browser or application profile.
    return SetEnvironmentVariableW(L"WEBVIEW2_USER_DATA_FOLDER", profile_path.c_str()) &&
           SetEnvironmentVariableW(L"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
               L"--disable-background-networking --disable-component-update --disable-sync --no-first-run --no-pings");
}

bool IsFixtureProfile(ICoreWebView2Environment* env) {
    ComPtr<ICoreWebView2Environment7> env7;
    if (FAILED(env->QueryInterface(IID_PPV_ARGS(env7.GetAddressOf())))) return false;
    LPWSTR actual = nullptr;
    if (FAILED(env7->get_UserDataFolder(&actual)) || !actual) return false;
    std::wstring path(actual);
    CoTaskMemFree(actual);
    while (!path.empty() && (path.back() == L'\\' || path.back() == L'/')) path.pop_back();
    return _wcsicmp(path.c_str(), profile_path.c_str()) == 0;
}
} // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int) {
    if (!PrepareOutput()) return 2;
    Log(L"mode=production-navigation-guard-real-ui-and-viewport");
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return 2;

    WNDCLASSW wc{};
    wc.hInstance = instance;
    wc.lpfnWndProc = WindowProc;
    wc.lpszClassName = L"MoleHero.NavFixture";
    RegisterClassW(&wc);
    window_handle = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, wc.lpszClassName, L"",
        WS_POPUP, -32000, -32000, 700, 500, nullptr, nullptr, instance, nullptr);
    if (!window_handle) { Log(L"create window failed"); CoUninitialize(); return 2; }
    // Consume the launcher-supplied show state before showing offscreen and without activation.
    ShowWindow(window_handle, SW_HIDE);
    ShowWindow(window_handle, SW_SHOWNOACTIVATE);
    if (!SetTimer(window_handle, 1, 25000, nullptr)) { DestroyWindow(window_handle); CoUninitialize(); return 2; }

    auto options = Make<CoreWebView2EnvironmentOptions>();
    options->put_AdditionalBrowserArguments(L"--disable-background-networking --disable-component-update --disable-sync --no-first-run --no-pings");
    auto ready = Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>(
        [](HRESULT hr, ICoreWebView2Environment* env) -> HRESULT {
            if (FAILED(hr) || !env || !IsFixtureProfile(env)) {
                Log(L"environment or fixture profile error=" + std::to_wstring(static_cast<long>(hr)));
                PostQuitMessage(2);
                return S_OK;
            }
            environment = env;
            Log(L"isolated fixture profile verified");
            auto created = Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>(
                [](HRESULT hr2, ICoreWebView2Controller* ctrl) -> HRESULT {
                    if (FAILED(hr2) || !ctrl) { Log(L"controller error"); PostQuitMessage(2); return S_OK; }
                    controller = ctrl;
                    if (FAILED(controller->get_CoreWebView2(view.GetAddressOf())) || !view) { PostQuitMessage(2); return S_OK; }
                    ComPtr<ICoreWebView2Settings> settings;
                    ComPtr<ICoreWebView2Settings9> settings9;
                    if (FAILED(view->get_Settings(settings.GetAddressOf())) || FAILED(settings.As(&settings9)) ||
                        FAILED(settings9->put_IsNonClientRegionSupportEnabled(TRUE))) {
                        Log(L"WebView2 custom caption API unavailable"); PostQuitMessage(2); return S_OK;
                    }
                    RECT bounds{0, 0, 700, 500};
                    controller->put_Bounds(bounds);
                    EventRegistrationToken token{};
                    auto start = Callback<ICoreWebView2NavigationStartingEventHandler>(
                        [](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* args) -> HRESULT {
                            LPWSTR uri = nullptr;
                            BOOL user = FALSE, redirected = FALSE;
                            UINT64 id = 0;
                            args->get_Uri(&uri);
                            args->get_IsUserInitiated(&user);
                            args->get_IsRedirected(&redirected);
                            args->get_NavigationId(&id);
                            const auto decision = guard.Starting(args);
                            const bool allowed = decision == ShellNavigationGuard::Decision::Allow;
                            Log(L"start id=" + std::to_wstring(id) + L" uri=" + UriKind(uri) +
                                L" allowed=" + std::to_wstring(allowed) + L" user=" + std::to_wstring(user) +
                                L" redirected=" + std::to_wstring(redirected));
                            if (uri) CoTaskMemFree(uri);
                            if (second_requested) {
                                if (decision != ShellNavigationGuard::Decision::Reject) {
                                    args->put_Cancel(TRUE);
                                    PostQuitMessage(3);
                                    return S_OK;
                                }
                                second_rejected = true;
                                rejected_id = id;
                            } else if (!allowed) {
                                args->put_Cancel(TRUE);
                                PostQuitMessage(3);
                                return S_OK;
                            }
                            if (!allowed && FAILED(args->put_Cancel(TRUE))) PostQuitMessage(2);
                            return S_OK;
                        });
                    auto finish = Callback<ICoreWebView2NavigationCompletedEventHandler>(
                        [](ICoreWebView2* sender, ICoreWebView2NavigationCompletedEventArgs* args) -> HRESULT {
                            BOOL success = FALSE;
                            UINT64 id = 0;
                            COREWEBVIEW2_WEB_ERROR_STATUS status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
                            if (FAILED(args->get_NavigationId(&id)) || FAILED(args->get_IsSuccess(&success))) {
                                PostQuitMessage(2); return S_OK;
                            }
                            args->get_WebErrorStatus(&status);
                            LPWSTR source = nullptr;
                            sender->get_Source(&source);
                            const bool blank = source && !_wcsicmp(source, L"about:blank");
                            Log(L"completed id=" + std::to_wstring(id) + L" success=" + std::to_wstring(success) +
                                L" status=" + std::to_wstring(static_cast<int>(status)) + L" source=" + UriKind(source));
                            if (source) CoTaskMemFree(source);
                            const auto classification = guard.ClassifyCompletion(args);
                            if (classification == ShellNavigationGuard::Completion::QueryFailed || !blank) {
                                PostQuitMessage(3); return S_OK;
                            }
                            if (classification == ShellNavigationGuard::Completion::Initial) {
                                completed = true;
                                guard.Finish(success != FALSE);
                                if (!success) { PostQuitMessage(3); return S_OK; }
                                Log(L"initial completion accepted");
                                if (FAILED(sender->PostWebMessageAsJson(LR"({"type":"windowState","maximized":true})"))) {
                                    PostQuitMessage(2); return S_OK;
                                }
                            } else {
                                if (!second_rejected || id != rejected_id || success) { PostQuitMessage(3); return S_OK; }
                                second_completed = true;
                                Log(L"rejected completion ignored");
                            }
                            const HRESULT request = sender->PostWebMessageAsJson(L"{\"type\":\"requestViewport\"}");
                            Log(L"requested viewport hr=" + std::to_wstring(static_cast<long>(request)));
                            if (FAILED(request)) { PostQuitMessage(2); return S_OK; }
                            MaybeDone();
                            return S_OK;
                        });
                    auto message = Callback<ICoreWebView2WebMessageReceivedEventHandler>(
                        [](ICoreWebView2*, ICoreWebView2WebMessageReceivedEventArgs* args) -> HRESULT {
                            LPWSTR source = nullptr, text = nullptr;
                            args->get_Source(&source);
                            const HRESULT result = args->TryGetWebMessageAsString(&text);
                            const bool trusted = source && !_wcsicmp(source, L"about:blank") && guard.AllowsMessages();
                            const std::wstring msg = trusted && SUCCEEDED(result) && text ? text : L"";
                            if (msg == L"command minimize") window_commands |= 1;
                            if (msg == L"command maximize") window_commands |= 2;
                            if (msg == L"command close") window_commands |= 4;
                            bool fills_width = false;
                            const bool valid = msg.starts_with(L"viewport ") && ValidateViewport(msg.c_str(), fills_width);
                            Log(L"webmessage source=" + UriKind(source) + L" trusted=" + std::to_wstring(trusted) +
                                L" viewport_valid=" + std::to_wstring(valid));
                            if (text) CoTaskMemFree(text);
                            if (source) CoTaskMemFree(source);
                            if (valid) {
                                got_viewport = true;
                                if (!second_completed && !fills_width) got_wide_viewport = true;
                                if (second_completed && !got_post_rejection_viewport) {
                                    got_post_rejection_viewport = true;
                                    Log(L"valid viewport received after rejected navigation");
                                    const RECT tall{0, 0, 600, 800};
                                    if (!SetWindowPos(window_handle, nullptr, 0, 0, tall.right, tall.bottom,
                                                      SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) ||
                                        FAILED(controller->put_Bounds(tall))) {
                                        PostQuitMessage(2); return S_OK;
                                    }
                                    auto parsed = Callback<ICoreWebView2ExecuteScriptCompletedHandler>(
                                        [](HRESULT script_result, LPCWSTR value) -> HRESULT {
                                            if (FAILED(script_result) || !value || wcscmp(value, L"true") != 0) {
                                                Log(L"caption styles or restore state failed"); PostQuitMessage(3);
                                            } else {
                                                got_caption_styles = true;
                                                Log(L"caption drag/no-drag styles and restore state verified");
                                                MaybeDone();
                                            }
                                            return S_OK;
                                        });
                                    constexpr wchar_t script[] = LR"JS((() => {
                                        const bar = document.querySelector('.topbar');
                                        const buttons = [...document.querySelectorAll('.caption-button')];
                                        const region = element => getComputedStyle(element).getPropertyValue('app-region') ||
                                            getComputedStyle(element).getPropertyValue('-webkit-app-region');
                                        if (region(bar) !== 'drag' || region(buttons[0].parentElement) !== 'no-drag' ||
                                            buttons.length !== 3 || buttons[1].getAttribute('aria-label') !== '还原') return false;
                                        for (const button of buttons) button.click();
                                        return true;
                                    })())JS";
                                    if (!parsed || FAILED(view->ExecuteScript(script, parsed.Get()))) PostQuitMessage(2);
                                } else if (got_post_rejection_viewport && fills_width) got_tall_viewport = true;
                            }
                            MaybeDone();
                            return S_OK;
                        });
                    if (!start || !finish || !message ||
                        FAILED(view->add_NavigationStarting(start.Get(), &token)) ||
                        FAILED(view->add_NavigationCompleted(finish.Get(), &token)) ||
                        FAILED(view->add_WebMessageReceived(message.Get(), &token))) {
                        Log(L"event registration failed"); PostQuitMessage(2); return S_OK;
                    }
                    const std::wstring html = ReadRealHtml();
                    if (html.empty()) { Log(L"real HTML could not be read"); PostQuitMessage(2); return S_OK; }
                    guard.Arm();
                    const HRESULT result = view->NavigateToString(html.c_str());
                    Log(L"NavigateToString hr=" + std::to_wstring(static_cast<long>(result)));
                    if (FAILED(result)) { guard.Abort(); PostQuitMessage(2); }
                    return S_OK;
                });
            const HRESULT result = environment->CreateCoreWebView2Controller(window_handle, created.Get());
            if (FAILED(result)) { Log(L"create controller failed"); PostQuitMessage(2); }
            return S_OK;
        });
    const HRESULT result = CreateCoreWebView2EnvironmentWithOptions(nullptr, profile_path.c_str(), options.Get(), ready.Get());
    if (FAILED(result)) { Log(L"create environment failed"); DestroyWindow(window_handle); CoUninitialize(); return 2; }
    MSG msg{};
    BOOL next = 0;
    while ((next = GetMessageW(&msg, nullptr, 0, 0)) > 0) { TranslateMessage(&msg); DispatchMessageW(&msg); }
    const int exit_code = next < 0 ? 2 : static_cast<int>(msg.wParam);
    if (controller) controller->Close();
    view.Reset(); controller.Reset(); environment.Reset();
    DestroyWindow(window_handle);
    CoUninitialize();
    return exit_code;
}
