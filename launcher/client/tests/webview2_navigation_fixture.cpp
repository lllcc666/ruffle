#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <wrl.h>
#include <WebView2.h>
#include <WebView2EnvironmentOptions.h>
#include "../shell_navigation.h"
#include "../shell_paths.h"
#include "../shell_viewport.h"
#include "../shell_sidebar.h"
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
bool layerBStarted_ = false, layerBDone_ = false, layerBAwaiting_ = false, layerBFlexChecked_ = false;
int layerBPhase_ = 0;
RECT layerBounds_{0, 0, 1350, 618};
double layerBBaseW_ = 0, layerBBaseH_ = 0, layerBBaseDpr_ = 1;
double layerBBaseX_ = 0, layerBBaseY_ = 0;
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
    if (completed_ && gotVp_ && secRej_ && secDone_ && gotPostRejVp_ && gotWide_ && gotTall_ && gotCaption_ && gotDefault_ && layerBDone_ && cmds_ == 7) {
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

bool ValidateSidebarGeometryInvariants() {
    const int dpis[] = {96, 120, 144, 168, 192};
    const int widths[] = {546, 640, 683, 781, 860, 911, 1093, 1350, 1600};
    auto fail = [](const wchar_t* what, int dpi, int cssW) {
        Log(std::wstring(L"FAIL sidebar Layer A: ") + what + L" dpi=" + std::to_wstring(dpi) + L" cssW=" + std::to_wstring(cssW));
        return false;
    };
    auto adiff = [](double a, double b) { const double d = a - b; return d < 0 ? -d : d; };
    for (int dpi : dpis) {
        const int deltaPx = MulDiv(kSidebarDeltaW, dpi, 96);
        if (deltaPx != kSidebarDeltaW * dpi / 96) return fail(L"delta scale", dpi, 0);
        const int hardMinPx = MulDiv(144, dpi, 96);
        const int workRight = MulDiv(4000, dpi, 96);
        for (int cssW : widths) {
            const int expandedPx = MulDiv(cssW, dpi, 96);
            const int collapsedExpectPx = MulDiv(cssW - kSidebarDeltaW, dpi, 96);
            const SidebarTransition col = ComputeSidebarTransition(0, expandedPx, true, false, false, 0, deltaPx, hardMinPx, true, 0, workRight);
            if (col.targetW != collapsedExpectPx || col.baseCollapsedW != collapsedExpectPx) return fail(L"collapse target", dpi, cssW);
            const SidebarTransition exp = ComputeSidebarTransition(0, col.targetW, false, true, false, 0, deltaPx, hardMinPx, true, 0, workRight);
            if (exp.targetW != expandedPx || exp.baseCollapsedW != collapsedExpectPx) return fail(L"expand roundtrip", dpi, cssW);
            const RestoreZoomTarget rb = ComputeRestoreFromZoomTarget(0, collapsedExpectPx, false, true, deltaPx, hardMinPx, true, 0, workRight);
            if (!rb.needsAdjust || rb.targetW - deltaPx != collapsedExpectPx) return fail(L"restore R1-b", dpi, cssW);
            const RestoreZoomTarget ra = ComputeRestoreFromZoomTarget(0, expandedPx, true, false, deltaPx, hardMinPx, true, 0, workRight);
            if (!ra.needsAdjust || ra.targetW != expandedPx - deltaPx) return fail(L"restore R1-a", dpi, cssW);
            const RestoreZoomTarget rn = ComputeRestoreFromZoomTarget(0, expandedPx, true, true, deltaPx, hardMinPx, true, 0, workRight);
            if (rn.needsAdjust) return fail(L"restore unchanged", dpi, cssW);
            const int wr = MulDiv(2000, dpi, 96);
            const int overX = wr - collapsedExpectPx + MulDiv(100, dpi, 96);
            const SidebarTransition edge = ComputeSidebarTransition(overX, collapsedExpectPx, false, true, false, 0, deltaPx, hardMinPx, true, 0, wr);
            if (edge.targetW != expandedPx || edge.targetX != wr - expandedPx) return fail(L"right edge shift", dpi, cssW);
        }
    }
    const double dprs[] = {1.25, 1.5, 1.75};
    for (double dpr : dprs) {
        std::wistringstream in(L"10 48 990 560 " + std::to_wstring(dpr));
        in.imbue(std::locale::classic());
        ShellViewport v;
        const RECT bounds{0, 0, 4000, 3000};
        if (!ParseShellViewport(in, bounds, v)) return fail(L"fractional parse", 0, 0);
        const long expectW = std::lround(990.0 * dpr), expectH = std::lround(560.0 * dpr);
        const long expectL = std::lround(10.0 * dpr), expectT = std::lround(48.0 * dpr);
        if (adiff(v.rect.right - v.rect.left, static_cast<double>(expectW)) > 1 || adiff(v.rect.bottom - v.rect.top, static_cast<double>(expectH)) > 1 ||
            adiff(v.rect.left, static_cast<double>(expectL)) > 1 || adiff(v.rect.top, static_cast<double>(expectT)) > 1) return fail(L"fractional precision", 0, 0);
    }
    Log(L"PASS sidebar geometry invariants Layer A");
    return true;
}

double AbsDiff(double a, double b) { const double d = a - b; return d < 0 ? -d : d; }
long PhysPx(double css, double dpr) { return std::lround(css * dpr); }

bool ParseVpMsg(const wchar_t* t, ShellViewport& v) {
    if (!t) return false;
    std::wistringstream in{std::wstring(t)}; in.imbue(std::locale::classic());
    std::wstring kind; in >> kind;
    const RECT big{0, 0, 10000, 10000};
    return kind == L"viewport" && ParseShellViewport(in, big, v);
}

void LayerBFail(const wchar_t* what) {
    Log(std::wstring(L"FAIL sidebar Layer B: ") + what);
    PostQuitMessage(3);
}

void LayerBClickToggle() {
    auto done = Callback<ICoreWebView2ExecuteScriptCompletedHandler>([](HRESULT r, LPCWSTR) -> HRESULT {
        if (FAILED(r)) { Log(L"FAIL sidebar Layer B toggle click script"); PostQuitMessage(3); }
        return S_OK;
    });
    if (!done || FAILED(view_->ExecuteScript(L"document.querySelector('.toggle-panel-btn').click()", done.Get()))) LayerBFail(L"toggle click dispatch");
}

void LayerBPostSidebarAnim(bool open) {
    const wchar_t* j = open ? LR"({"type":"sidebarAnim","active":false,"open":true})" : LR"({"type":"sidebarAnim","active":false,"open":false})";
    if (FAILED(view_->PostWebMessageAsJson(j))) LayerBFail(L"post sidebarAnim");
}

void LayerBSetBounds(int w, int h) {
    layerBounds_ = RECT{0, 0, w, h};
    if (FAILED(ctrl_->put_Bounds(layerBounds_))) LayerBFail(L"put_Bounds");
}

void LayerBRecord(const ShellViewport& v) {
    layerBBaseW_ = v.width; layerBBaseH_ = v.height; layerBBaseDpr_ = v.dpr; layerBBaseX_ = v.x; layerBBaseY_ = v.y;
    Log(L"Layer B baseline cssW=" + std::to_wstring(v.width) + L" cssH=" + std::to_wstring(v.height) + L" dpr=" + std::to_wstring(v.dpr));
}

bool LayerBMatches(const ShellViewport& v) {
    if (layerBBaseW_ <= 0) return false;
    const long w = PhysPx(v.width, v.dpr), h = PhysPx(v.height, v.dpr);
    const long bw = PhysPx(layerBBaseW_, layerBBaseDpr_), bh = PhysPx(layerBBaseH_, layerBBaseDpr_);
    const long dw = w >= bw ? w - bw : bw - w, dh = h >= bh ? h - bh : bh - h;
    const long bx = PhysPx(layerBBaseX_, layerBBaseDpr_), by = PhysPx(layerBBaseY_, layerBBaseDpr_);
    const long px = PhysPx(v.x, v.dpr), py = PhysPx(v.y, v.dpr);
    const long dx = px >= bx ? px - bx : bx - px, dy = py >= by ? py - by : by - py;
    return dw <= 1 && dh <= 1 && dx <= 1 && dy <= 1 && std::lround(w * 1184.0 / 990.0) == std::lround(bw * 1184.0 / 990.0);
}

void LayerBCheckMaxCollapsedFlex() {
    auto done = Callback<ICoreWebView2ExecuteScriptCompletedHandler>([](HRESULT r, LPCWSTR val) -> HRESULT {
        if (FAILED(r) || !val || wcscmp(val, L"true") != 0) { Log(L"FAIL sidebar Layer B maximized-collapsed flexBasis != 340px"); PostQuitMessage(3); return S_OK; }
        Log(L"PASS sidebar Layer B maximized-collapsed flexBasis 340px");
        layerBPhase_ = 8; layerBAwaiting_ = false;
        if (FAILED(view_->PostWebMessageAsJson(LR"({"type":"windowState","maximized":false})"))) { LayerBFail(L"R1-a post restored"); return S_OK; }
        LayerBSetBounds(560, 720); layerBAwaiting_ = true;
        return S_OK;
    });
    constexpr wchar_t flexJs[] = LR"JS((()=>{const e=document.querySelector('.side-slot');return !!e && getComputedStyle(e).flexBasis==='340px';})())JS";
    if (!done || FAILED(view_->ExecuteScript(flexJs, done.Get()))) LayerBFail(L"flexBasis script dispatch");
}

void LayerBOnViewport(const wchar_t* t) {
    if (!layerBStarted_ || layerBDone_ || !layerBAwaiting_) return;
    ShellViewport v;
    if (!ParseVpMsg(t, v)) return;
    switch (layerBPhase_) {
    case 0:
        if (AbsDiff(v.width, 990.0) > 1 || AbsDiff(v.height, 560.0) > 1) return;
        LayerBRecord(v); layerBPhase_ = 1; layerBAwaiting_ = false; LayerBClickToggle(); break;
    case 1:
        if (!LayerBMatches(v)) return;
        Log(L"PASS sidebar Layer B case1 1350 collapse keeps game viewport");
        layerBPhase_ = 2; layerBAwaiting_ = false; LayerBClickToggle(); break;
    case 2:
        if (!LayerBMatches(v)) return;
        Log(L"PASS sidebar Layer B case1 1350 expand keeps game viewport");
        layerBBaseW_ = 0; layerBPhase_ = 3; LayerBSetBounds(900, 720); layerBAwaiting_ = true; break;
    case 3:
        if (AbsDiff(v.width, 540.0) > 1 || AbsDiff(v.height, 540.0 * 560.0 / 990.0) > 1) return;
        LayerBRecord(v); layerBPhase_ = 4; layerBAwaiting_ = false; LayerBClickToggle(); break;
    case 4:
        if (!LayerBMatches(v)) return;
        Log(L"PASS sidebar Layer B case2 900 collapse keeps game viewport");
        layerBPhase_ = 5; layerBAwaiting_ = false; LayerBClickToggle(); break;
    case 5:
        if (!LayerBMatches(v)) return;
        Log(L"PASS sidebar Layer B case2 900 expand keeps game viewport");
        layerBPhase_ = 6; layerBAwaiting_ = false;
        if (FAILED(view_->PostWebMessageAsJson(LR"({"type":"windowState","maximized":true})"))) LayerBFail(L"post maximized");
        layerBAwaiting_ = true; break;
    case 6:
        if (AbsDiff(v.width, 540.0) > 1 || AbsDiff(v.height, 540.0 * 560.0 / 990.0) > 1) return;
        Log(L"PASS sidebar Layer B case3 maximized settle 540x305");
        layerBPhase_ = 7; layerBAwaiting_ = false; LayerBClickToggle(); break;
    case 7:
        if (!LayerBMatches(v)) return;
        Log(L"PASS sidebar Layer B case3 maximized collapse keeps game viewport");
        layerBFlexChecked_ = true; LayerBCheckMaxCollapsedFlex(); break;
    case 8:
        if (!LayerBMatches(v)) return;
        Log(L"PASS sidebar Layer B R1-a restore-to-collapsed 900x720->560x720 keeps game viewport");
        layerBPhase_ = 9; layerBAwaiting_ = false; LayerBClickToggle(); break;
    case 9:
        if (!LayerBMatches(v)) return;
        Log(L"PASS sidebar Layer B case3 expand after R1-a restore keeps game viewport");
        layerBDone_ = true; layerBAwaiting_ = false;
        Log(L"PASS sidebar Layer B end-to-end (1350 / 900 / maximized + R1-a)");
        break;
    default: break;
    }
}

void LayerBOnCommand(bool open) {
    switch (layerBPhase_) {
    case 1:
        if (open) { LayerBFail(L"case1 expected setSidebar 0"); return; }
        LayerBSetBounds(1010, 618); LayerBPostSidebarAnim(false); layerBAwaiting_ = true; break;
    case 2:
        if (!open) { LayerBFail(L"case1 expected setSidebar 1"); return; }
        LayerBSetBounds(1350, 618); LayerBPostSidebarAnim(true); layerBAwaiting_ = true; break;
    case 4:
        if (open) { LayerBFail(L"case2 expected setSidebar 0"); return; }
        LayerBSetBounds(560, 720); LayerBPostSidebarAnim(false); layerBAwaiting_ = true; break;
    case 5:
        if (!open) { LayerBFail(L"case2 expected setSidebar 1"); return; }
        LayerBSetBounds(900, 720); LayerBPostSidebarAnim(true); layerBAwaiting_ = true; break;
    case 7:
        if (open) { LayerBFail(L"case3 expected setSidebar 0"); return; }
        LayerBPostSidebarAnim(false); layerBAwaiting_ = true; break;
    case 9:
        if (!open) { LayerBFail(L"case3 expected setSidebar 1 after R1-a restore"); return; }
        LayerBSetBounds(900, 720); LayerBPostSidebarAnim(true); layerBAwaiting_ = true; break;
    default:
        LayerBFail(L"unexpected setSidebar command"); break;
    }
}

void StartLayerB() {
    layerBStarted_ = true; layerBPhase_ = 0; layerBAwaiting_ = true;
    layerBounds_ = RECT{0, 0, 1350, 618};
    Log(L"Layer B start: leave maximized at 1350x618");
    if (FAILED(view_->PostWebMessageAsJson(LR"({"type":"windowState","maximized":false})"))) LayerBFail(L"post windowState false");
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
    const RECT bounds{0, 0, 1350, 618};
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
    if (!ValidateSidebarGeometryInvariants()) { Log(L"sidebar geometry invariants Layer A failed"); return 3; }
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
                if (msg == L"command setSidebar 0" || msg == L"command setSidebar 1") {
                    if (layerBStarted_) LayerBOnCommand(msg == L"command setSidebar 1");
                    MaybeDone(); return S_OK;
                }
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
                                const RECT def{0, 0, 1350, 618};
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
                if (layerBStarted_) LayerBOnViewport(msg.c_str());
                if (gotDefault_ && !layerBStarted_) StartLayerB();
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
