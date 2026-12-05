// plan: host one embedded page, serve a read-only local Client, and never navigate to the network.
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <winternl.h>
#include <shellapi.h>
#include <shlobj.h>
#include <wrl.h>
#include <WebView2.h>
#include <WebView2EnvironmentOptions.h>
#include "molehero_embedded.h"

#include <algorithm>
#include <cstring>
#include <cwchar>
#include <limits>
#include <memory>
#include <new>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#pragma comment(lib, "ntdll.lib")
#pragma comment(lib, "ole32.lib")
#pragma comment(lib, "shell32.lib")
#pragma comment(lib, "user32.lib")
#pragma comment(lib, "uuid.lib")

namespace {
using Microsoft::WRL::Callback;
using Microsoft::WRL::ComPtr;
using Microsoft::WRL::Make;
using namespace std::literals::string_view_literals;

constexpr auto kTitle = L"MoleHero WebView2 (Offline)";
constexpr auto kShellUrl = L"https://molehero.invalid/index.html";
constexpr auto kOrigin = L"https://molehero.invalid"sv;
constexpr auto kClientPrefix = L"/client/"sv;
constexpr auto kProfileName = L"MoleHero.WebView2.Offline";
constexpr UINT kFailed = WM_APP + 1;
constexpr DWORD kAssetLimit = 128u * 1024u * 1024u;
constexpr DWORD kPathLimit = 32768;
constexpr wchar_t kHeaders[] =
    L"Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n"
    L"Referrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\n"
    L"X-DNS-Prefetch-Control: off\r\n"
    L"Content-Security-Policy: default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; "
    L"style-src 'self' 'unsafe-inline'; connect-src https://molehero.invalid; "
    L"img-src 'self' data: blob:; media-src 'self' data: blob:; font-src 'self' data: blob:; "
    L"worker-src blob:; base-uri 'none'; object-src 'none'; frame-src 'none'; "
    L"frame-ancestors 'none'; form-action 'none'\r\n";

using Handle = std::unique_ptr<void, decltype(&CloseHandle)>;
using TaskString = std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)>;
Handle Own(HANDLE h = nullptr) { return Handle(h == INVALID_HANDLE_VALUE ? nullptr : h, CloseHandle); }

bool StartsWith(std::wstring_view s, std::wstring_view prefix) {
    return s.substr(0, prefix.size()) == prefix;
}

bool EqualPath(std::wstring_view a, std::wstring_view b) {
    return a.size() == b.size() && CompareStringOrdinal(a.data(), static_cast<int>(a.size()),
        b.data(), static_cast<int>(b.size()), TRUE) == CSTR_EQUAL;
}

bool IsAtOrBelow(std::wstring_view path, std::wstring_view root) {
    return path.size() >= root.size() && EqualPath(path.substr(0, root.size()), root) &&
        (path.size() == root.size() || path[root.size()] == L'\\');
}

bool IsDrivePath(std::wstring_view s) {
    return s.size() >= 3 && ((s[0] >= L'A' && s[0] <= L'Z') || (s[0] >= L'a' && s[0] <= L'z')) &&
        s[1] == L':' && s[2] == L'\\';
}

bool ValidComponent(std::wstring_view part) {
    if (part.empty() || part.size() > 255 || part.back() == L'.' || part.back() == L' ') return false;
    for (wchar_t c : part) {
        if (c < 0x20 || c == 0x7f || L"<>:\"/\\|?*"sv.find(c) != std::wstring_view::npos) return false;
    }
    auto stem = part.substr(0, part.find(L'.'));
    while (!stem.empty() && stem.back() == L' ') stem.remove_suffix(1);
    for (auto device : { L"CON"sv, L"PRN"sv, L"AUX"sv, L"NUL"sv, L"CONIN$"sv, L"CONOUT$"sv, L"CLOCK$"sv }) {
        if (EqualPath(stem, device)) return false;
    }
    if (stem.size() == 4 && (EqualPath(stem.substr(0, 3), L"COM") || EqualPath(stem.substr(0, 3), L"LPT")) &&
        L"0123456789\u00b9\u00b2\u00b3"sv.find(stem[3]) != std::wstring_view::npos) return false;
    return true;
}

std::wstring FinalName(HANDLE h, DWORD volumeStyle = VOLUME_NAME_GUID) {
    const DWORD needed = GetFinalPathNameByHandleW(h, nullptr, 0, volumeStyle | FILE_NAME_NORMALIZED);
    if (!needed || needed > kPathLimit) return {};
    std::wstring path(needed, L'\0');
    const DWORD size = GetFinalPathNameByHandleW(h, path.data(), needed, volumeStyle | FILE_NAME_NORMALIZED);
    if (!size || size >= needed) return {};
    path.resize(size);
    return path;
}

// A Win32 string-prefix check alone would follow junctions before denying a request.
// Open each component relative to an already open local directory, without reparsing.
Handle OpenPart(HANDLE parent, std::wstring_view part, bool directory, bool createProfile = false) {
    if (!ValidComponent(part)) return Own();
    const auto bytes = static_cast<USHORT>(part.size() * sizeof(wchar_t));
    UNICODE_STRING name{bytes, bytes, const_cast<PWSTR>(part.data())};
    OBJECT_ATTRIBUTES object{sizeof(object), parent, &name, OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE, nullptr, nullptr};
    IO_STATUS_BLOCK io{};
    HANDLE raw = nullptr;
    const ACCESS_MASK access = SYNCHRONIZE | FILE_READ_ATTRIBUTES | (directory ? FILE_TRAVERSE : FILE_READ_DATA);
    const ULONG sharing = directory ? FILE_SHARE_READ | FILE_SHARE_WRITE : FILE_SHARE_READ;
    const ULONG options = FILE_OPEN_REPARSE_POINT | FILE_OPEN_NO_RECALL | FILE_SYNCHRONOUS_IO_NONALERT |
        (directory ? FILE_DIRECTORY_FILE : FILE_NON_DIRECTORY_FILE);
    if (NtCreateFile(&raw, access, &object, &io, nullptr, FILE_ATTRIBUTE_NORMAL, sharing,
            createProfile ? FILE_OPEN_IF : FILE_OPEN, options, nullptr, 0) < 0) return Own();
    auto h = Own(raw);
    BY_HANDLE_FILE_INFORMATION info{};
    if (GetFileType(h.get()) != FILE_TYPE_DISK || !GetFileInformationByHandle(h.get(), &info) ||
        (info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_OFFLINE |
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN)) ||
        (!directory && info.nNumberOfLinks != 1)) return Own();
    return h;
}

struct Directory {
    Handle handle = Own();
    std::wstring path;
};

Directory OpenLocalDirectory(std::wstring raw) {
    std::replace(raw.begin(), raw.end(), L'/', L'\\');
    if (raw.empty() || raw[0] == L'\\' || (raw.find(L':') != std::wstring::npos &&
        (!IsDrivePath(raw) || raw.find(L':', 2) != std::wstring::npos))) return {};
    const DWORD needed = GetFullPathNameW(raw.c_str(), 0, nullptr, nullptr);
    if (!needed || needed > kPathLimit) return {};
    std::wstring full(needed, L'\0');
    const DWORD size = GetFullPathNameW(raw.c_str(), needed, full.data(), nullptr);
    if (!size || size >= needed) return {};
    full.resize(size);
    while (full.size() > 3 && full.back() == L'\\') full.pop_back();
    if (!IsDrivePath(full) || full.size() == 3) return {};
    const auto drive = full.substr(0, 3);
    const UINT type = GetDriveTypeW(drive.c_str());
    if (type != DRIVE_FIXED && type != DRIVE_REMOVABLE && type != DRIVE_CDROM && type != DRIVE_RAMDISK) return {};
    wchar_t volume[MAX_PATH]{};
    if (!GetVolumeNameForVolumeMountPointW(drive.c_str(), volume, MAX_PATH) ||
        !StartsWith(volume, L"\\\\?\\Volume{")) return {};
    // Use the GUID, not a drive letter that could be remapped after validation.
    auto h = Own(CreateFileW(volume, FILE_TRAVERSE | FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE,
        nullptr, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
    if (!h || GetFileType(h.get()) != FILE_TYPE_DISK) return {};
    std::wstring expected = volume;
    auto rest = std::wstring_view(full).substr(3);
    while (!rest.empty()) {
        const auto sep = rest.find(L'\\');
        const auto part = rest.substr(0, sep);
        h = OpenPart(h.get(), part, true);
        if (!h) return {};
        expected.append(part);
        if (sep == std::wstring_view::npos) break;
        expected += L'\\';
        rest.remove_prefix(sep + 1);
    }
    auto actual = FinalName(h.get());
    if (!EqualPath(actual, expected)) return {};
    return {std::move(h), std::move(actual)};
}

int Hex(wchar_t c) {
    if (c >= L'0' && c <= L'9') return c - L'0';
    if (c >= L'a' && c <= L'f') return c - L'a' + 10;
    if (c >= L'A' && c <= L'F') return c - L'A' + 10;
    return -1;
}

std::wstring DecodeComponent(std::wstring_view part) {
    std::string bytes;
    for (size_t i = 0; i < part.size(); ++i) {
        int c = part[i];
        if (c == L'%') {
            if (i + 2 >= part.size()) return {};
            const int hi = Hex(part[i + 1]), lo = Hex(part[i + 2]);
            if (hi < 0 || lo < 0) return {};
            c = hi * 16 + lo;
            i += 2;
            // Decode spaces, UTF-8 and unreserved bytes only; no escaped dots,
            // separators, delimiters, ADS colons or second-round percent escapes.
            if (c != 0x20 && c < 0x80 && !(c >= '0' && c <= '9') && !(c >= 'a' && c <= 'z') &&
                !(c >= 'A' && c <= 'Z') && c != '-' && c != '_' && c != '~') return {};
        } else if (c > 0x7f) {
            return {}; // WebView2 supplies a serialized URI, not a native path.
        }
        bytes.push_back(static_cast<char>(c));
    }
    if (bytes.empty()) return {};
    std::wstring name(bytes.size(), L'\0');
    const int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes.data(), static_cast<int>(bytes.size()),
        name.data(), static_cast<int>(name.size()));
    if (!count) return {};
    name.resize(count);
    if (!ValidComponent(name)) return {};
    return name;
}

const wchar_t* ClientMime(std::wstring_view name) {
    const auto dot = name.find_last_of(L'.');
    if (dot == std::wstring_view::npos) return nullptr;
    const auto ext = name.substr(dot);
    struct Entry { std::wstring_view ext; const wchar_t* mime; };
    static constexpr Entry allowed[] = {
        {L".swf", L"application/x-shockwave-flash"}, {L".xml", L"text/plain"}, {L".txt", L"text/plain"},
        {L".json", L"text/plain"}, {L".dat", L"application/octet-stream"}, {L".bin", L"application/octet-stream"},
        {L".png", L"image/png"}, {L".jpg", L"image/jpeg"}, {L".jpeg", L"image/jpeg"},
        {L".gif", L"image/gif"}, {L".bmp", L"image/bmp"}, {L".webp", L"image/webp"},
        {L".mp3", L"audio/mpeg"}, {L".ogg", L"audio/ogg"}, {L".wav", L"audio/wav"}, {L".flv", L"video/x-flv"},
    };
    for (const auto& a : allowed) if (EqualPath(ext, a.ext)) return a.mime;
    return nullptr;
}

Handle OpenClientFile(const Directory& root, const std::vector<std::wstring>& parts, DWORD& size) {
    Handle h = Own();
    std::wstring expected = root.path;
    for (size_t i = 0; i < parts.size(); ++i) {
        h = OpenPart(i == 0 ? root.handle.get() : h.get(), parts[i], i + 1 < parts.size());
        if (!h) return Own();
        expected += L'\\';
        expected += parts[i];
    }
    LARGE_INTEGER length{};
    // Require the precise canonical path (no short-name aliases) and stream the same handle.
    if (!h || !EqualPath(FinalName(h.get()), expected) || !GetFileSizeEx(h.get(), &length) ||
        length.QuadPart < 0 || length.QuadPart > kAssetLimit) return Own();
    size = static_cast<DWORD>(length.QuadPart);
    return h;
}

bool HasClientSwf(const Directory& root) {
    DWORD size{}, read{};
    auto file = OpenClientFile(root, {L"Client.swf"}, size);
    char header[8]{};
    return file && size >= sizeof(header) && ReadFile(file.get(), header, sizeof(header), &read, nullptr) &&
        read == sizeof(header) && (header[0] == 'F' || header[0] == 'C' || header[0] == 'Z') &&
        header[1] == 'W' && header[2] == 'S';
}

struct Body {
    Handle file = Own();
    const BYTE* memory = nullptr;
    DWORD size = 0;
    SRWLOCK lock = SRWLOCK_INIT;
};

class Lock {
public:
    explicit Lock(SRWLOCK& lock) : lock_(lock) { AcquireSRWLockExclusive(&lock_); }
    ~Lock() { ReleaseSRWLockExclusive(&lock_); }
    Lock(const Lock&) = delete;
    Lock& operator=(const Lock&) = delete;
private:
    SRWLOCK& lock_;
};

// Agile and read-only; clones share the backing handle safely but have separate cursors.
class ReadStream final : public Microsoft::WRL::RuntimeClass<Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>,
    Microsoft::WRL::ChainInterfaces<IStream, ISequentialStream>, Microsoft::WRL::FtmBase> {
public:
    ReadStream(std::shared_ptr<Body> body, LONGLONG position) : body_(std::move(body)), position_(position) {}

    HRESULT STDMETHODCALLTYPE Read(void* out, ULONG count, ULONG* read) override {
        if (read) *read = 0;
        if (!out && count) return STG_E_INVALIDPOINTER;
        Lock lock(body_->lock);
        DWORD take = static_cast<DWORD>(std::min<LONGLONG>(count, std::max<LONGLONG>(0, body_->size - position_)));
        if (take) {
            if (body_->file) {
                LARGE_INTEGER offset{};
                offset.QuadPart = position_;
                if (!SetFilePointerEx(body_->file.get(), offset, nullptr, FILE_BEGIN) ||
                    !ReadFile(body_->file.get(), out, take, &take, nullptr)) return HRESULT_FROM_WIN32(GetLastError());
            } else {
                std::memcpy(out, body_->memory + position_, take);
            }
            position_ += take;
        }
        if (read) *read = take;
        return take == count ? S_OK : S_FALSE;
    }
    HRESULT STDMETHODCALLTYPE Write(const void*, ULONG, ULONG* written) override {
        if (written) *written = 0;
        return STG_E_ACCESSDENIED;
    }
    HRESULT STDMETHODCALLTYPE Seek(LARGE_INTEGER delta, DWORD origin, ULARGE_INTEGER* result) override {
        Lock lock(body_->lock);
        if (origin != STREAM_SEEK_SET && origin != STREAM_SEEK_CUR && origin != STREAM_SEEK_END) {
            return STG_E_INVALIDFUNCTION;
        }
        const LONGLONG base = origin == STREAM_SEEK_CUR ? position_ : origin == STREAM_SEEK_END ? body_->size : 0;
        if (delta.QuadPart < -base || delta.QuadPart > (std::numeric_limits<LONGLONG>::max)() - base) {
            return STG_E_INVALIDFUNCTION;
        }
        position_ = base + delta.QuadPart;
        if (result) result->QuadPart = position_;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE SetSize(ULARGE_INTEGER) override { return STG_E_ACCESSDENIED; }
    HRESULT STDMETHODCALLTYPE CopyTo(IStream* to, ULARGE_INTEGER count, ULARGE_INTEGER* read,
        ULARGE_INTEGER* written) override {
        if (read) read->QuadPart = 0;
        if (written) written->QuadPart = 0;
        if (!to) return STG_E_INVALIDPOINTER;
        BYTE chunk[16384];
        while (count.QuadPart) {
            ULONG got{}, sent{};
            HRESULT hr = Read(chunk, static_cast<ULONG>(std::min<ULONGLONG>(sizeof(chunk), count.QuadPart)), &got);
            if (FAILED(hr)) return hr;
            if (!got) return S_FALSE;
            if (read) read->QuadPart += got;
            hr = to->Write(chunk, got, &sent);
            if (written) written->QuadPart += sent;
            if (FAILED(hr)) return hr;
            if (sent != got) return STG_E_MEDIUMFULL;
            count.QuadPart -= got;
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Commit(DWORD) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE Revert() override { return STG_E_INVALIDFUNCTION; }
    HRESULT STDMETHODCALLTYPE LockRegion(ULARGE_INTEGER, ULARGE_INTEGER, DWORD) override { return STG_E_INVALIDFUNCTION; }
    HRESULT STDMETHODCALLTYPE UnlockRegion(ULARGE_INTEGER, ULARGE_INTEGER, DWORD) override { return STG_E_INVALIDFUNCTION; }
    HRESULT STDMETHODCALLTYPE Stat(STATSTG* stat, DWORD) override {
        if (!stat) return STG_E_INVALIDPOINTER;
        *stat = {};
        stat->type = STGTY_STREAM;
        stat->cbSize.QuadPart = body_->size;
        stat->grfMode = STGM_READ;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Clone(IStream** out) override {
        if (!out) return STG_E_INVALIDPOINTER;
        *out = nullptr;
        LONGLONG cursor;
        { Lock lock(body_->lock); cursor = position_; }
        auto clone = Make<ReadStream>(body_, cursor);
        if (!clone) return E_OUTOFMEMORY;
        *out = clone.Detach();
        return S_OK;
    }
private:
    const std::shared_ptr<Body> body_;
    LONGLONG position_;
};

class Host final : public std::enable_shared_from_this<Host> {
public:
    Host(Directory client, Directory profile, std::wstring profilePath)
        : client_(std::move(client)), profile_(std::move(profile)), profilePath_(std::move(profilePath)) {}

    void Start() {
        auto options = Make<CoreWebView2EnvironmentOptions>();
        auto ready = Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>(
            [weak = weak_from_this()](HRESULT hr, ICoreWebView2Environment* env) -> HRESULT {
                if (auto self = weak.lock(); self && self->window_ && !self->failure_) self->OnEnvironment(hr, env);
                return S_OK;
            });
        HRESULT hr = E_OUTOFMEMORY;
        if (options && ready && SUCCEEDED(hr = options->put_ReleaseChannels(COREWEBVIEW2_RELEASE_CHANNELS_STABLE)) &&
            SUCCEEDED(hr = options->put_AdditionalBrowserArguments(L"--disable-background-networking --no-pings"))) {
            hr = CreateCoreWebView2EnvironmentWithOptions(nullptr, profilePath_.c_str(), options.Get(), ready.Get());
        }
        if (FAILED(hr)) Fail(kRuntimeError, hr);
    }

    static LRESULT CALLBACK WindowProc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam) {
        auto* self = reinterpret_cast<Host*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
        if (message == WM_NCCREATE) {
            self = static_cast<Host*>(reinterpret_cast<CREATESTRUCTW*>(lparam)->lpCreateParams);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
            self->window_ = hwnd;
        }
        if (!self) return DefWindowProcW(hwnd, message, wparam, lparam);
        switch (message) {
        case WM_SIZE:
            self->Resize();
            return 0;
        case WM_MOVE:
            if (self->controller_) self->controller_->NotifyParentWindowPositionChanged();
            break;
        case kFailed: {
            wchar_t text[560]{};
            swprintf_s(text, L"%ls\n\nHRESULT: 0x%08lX", self->failure_, static_cast<unsigned long>(self->error_));
            MessageBoxW(hwnd, text, kTitle, MB_OK | MB_ICONERROR);
            if (self->window_) DestroyWindow(hwnd);
            return 0;
        }
        case WM_DESTROY:
            self->window_ = nullptr; // Invalidate before closing controller or dispatching more callbacks.
            if (self->controller_) self->controller_->Close(); // Releases all WebView handlers.
            self->web_.Reset();
            self->controller_.Reset();
            self->blocked_.Reset();
            self->environment_.Reset();
            PostQuitMessage(self->failure_ ? 1 : 0);
            return 0;
        case WM_NCDESTROY:
            self->window_ = nullptr;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            break;
        }
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }

private:
    static constexpr auto kRuntimeError = L"Could not start Microsoft Edge WebView2. Install or update the "
        L"Microsoft Edge WebView2 Evergreen Runtime separately, and check that LocalAppData is writable.";

    void Fail(const wchar_t* what, HRESULT hr) {
        if (!window_ || failure_) return;
        failure_ = what;
        error_ = hr;
        // WebView2 callbacks must not run a modal message loop.
        if (!PostMessageW(window_, kFailed, 0, 0)) PostQuitMessage(1);
    }

    void Resize() const {
        RECT bounds{};
        if (controller_ && GetClientRect(window_, &bounds)) controller_->put_Bounds(bounds);
    }

    void OnEnvironment(HRESULT hr, ICoreWebView2Environment* env) {
        if (FAILED(hr) || !env) { Fail(kRuntimeError, FAILED(hr) ? hr : E_POINTER); return; }
        environment_ = env;
        ComPtr<ICoreWebView2Environment10> profiles;
        ComPtr<ICoreWebView2ControllerOptions> options;
        if (FAILED(hr = environment_.As(&profiles))) { Fail(kRuntimeError, hr); return; }
        PWSTR raw = nullptr;
        hr = profiles->get_UserDataFolder(&raw);
        const TaskString actual(raw, CoTaskMemFree);
        if (FAILED(hr) || !actual || !EqualPath(actual.get(), profilePath_)) {
            Fail(L"WebView2 did not use the requested LocalAppData profile. Check WebView2 policy.", FAILED(hr) ? hr : E_ACCESSDENIED);
            return;
        }
        // Never reuse a previous web session's cache, storage or service workers.
        if (FAILED(hr = profiles->CreateCoreWebView2ControllerOptions(&options)) || !options ||
            FAILED(hr = options->put_IsInPrivateModeEnabled(TRUE))) {
            Fail(kRuntimeError, FAILED(hr) ? hr : E_POINTER);
            return;
        }
        auto ready = Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>(
            [weak = weak_from_this()](HRESULT result, ICoreWebView2Controller* controller) -> HRESULT {
                if (auto self = weak.lock(); self && self->window_ && !self->failure_) {
                    self->OnController(result, controller);
                } else if (controller) {
                    controller->Close();
                }
                return S_OK;
            });
        hr = ready ? profiles->CreateCoreWebView2ControllerWithOptions(window_, options.Get(), ready.Get()) : E_OUTOFMEMORY;
        if (FAILED(hr)) Fail(kRuntimeError, hr);
    }

    void OnController(HRESULT hr, ICoreWebView2Controller* controller) {
        if (FAILED(hr) || !controller) {
            if (controller) controller->Close();
            Fail(kRuntimeError, FAILED(hr) ? hr : E_POINTER);
            return;
        }
        controller_ = controller;
        ComPtr<ICoreWebView2> base;
        if (FAILED(hr = controller->get_CoreWebView2(&base)) || !base || FAILED(hr = base.As(&web_))) {
            Fail(L"This WebView2 Runtime cannot install the required all-source request filter. Update Evergreen.",
                FAILED(hr) ? hr : E_POINTER);
            return;
        }
        if (FAILED(hr = Configure())) { Fail(L"Could not secure the offline WebView2 session.", hr); return; }
        Resize();
        if (FAILED(hr = controller_->put_IsVisible(TRUE)) || FAILED(hr = web_->Navigate(kShellUrl))) {
            Fail(L"Could not open the embedded MoleHero page.", hr);
        }
    }

    template<class Handler, class Add, class Fn>
    HRESULT Register(Add method, Fn fn) {
        auto handler = Callback<Handler>(fn);
        EventRegistrationToken token{}; // Controller::Close releases these registrations together.
        return handler ? (web_.Get()->*method)(handler.Get(), &token) : E_OUTOFMEMORY;
    }

    HRESULT Configure() {
        ComPtr<ICoreWebView2Settings> settings;
        ComPtr<ICoreWebView2Settings3> keys;
        ComPtr<ICoreWebView2Controller4> controller4;
        HRESULT hr;
        if (FAILED(hr = web_->get_Settings(&settings)) || !settings) return FAILED(hr) ? hr : E_POINTER;
        if (FAILED(hr = settings.As(&keys)) || FAILED(hr = controller_.As(&controller4)) ||
            FAILED(hr = settings->put_AreDevToolsEnabled(FALSE)) || FAILED(hr = settings->put_IsWebMessageEnabled(FALSE)) ||
            FAILED(hr = settings->put_AreHostObjectsAllowed(FALSE)) ||
            FAILED(hr = settings->put_AreDefaultContextMenusEnabled(FALSE)) ||
            FAILED(hr = settings->put_AreDefaultScriptDialogsEnabled(FALSE)) ||
            FAILED(hr = settings->put_IsBuiltInErrorPageEnabled(FALSE)) ||
            FAILED(hr = settings->put_IsStatusBarEnabled(FALSE)) ||
            FAILED(hr = keys->put_AreBrowserAcceleratorKeysEnabled(FALSE)) ||
            FAILED(hr = controller4->put_AllowExternalDrop(FALSE))) return hr;

        if (FAILED(hr = environment_->CreateWebResourceResponse(nullptr, 403, L"Forbidden", kHeaders, &blocked_)) ||
            !blocked_) return FAILED(hr) ? hr : E_POINTER;
        const auto weak = weak_from_this();
        if (FAILED(hr = Register<ICoreWebView2NavigationStartingEventHandler>(&ICoreWebView2::add_NavigationStarting,
                [weak](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* args) -> HRESULT {
                    if (auto self = weak.lock(); self && self->window_ && !self->failure_ && !self->started_) {
                        PWSTR raw = nullptr;
                        const HRESULT uri = args->get_Uri(&raw);
                        TaskString url(raw, CoTaskMemFree);
                        if (SUCCEEDED(uri) && url && std::wstring_view(url.get()) == kShellUrl &&
                            SUCCEEDED(args->get_NavigationId(&self->navigation_))) {
                            self->started_ = true;
                            return S_OK;
                        }
                    }
                    return args->put_Cancel(TRUE);
                })) ||
            FAILED(hr = Register<ICoreWebView2NavigationCompletedEventHandler>(&ICoreWebView2::add_NavigationCompleted,
                [weak](ICoreWebView2*, ICoreWebView2NavigationCompletedEventArgs* args) -> HRESULT {
                    UINT64 id{};
                    BOOL success = FALSE;
                    if (auto self = weak.lock(); self && self->started_ &&
                        SUCCEEDED(args->get_NavigationId(&id)) && id == self->navigation_ &&
                        SUCCEEDED(args->get_IsSuccess(&success)) && !success) {
                        self->Fail(L"The embedded MoleHero page did not load.", E_FAIL);
                    }
                    return S_OK;
                })) ||
            FAILED(hr = Register<ICoreWebView2NavigationStartingEventHandler>(&ICoreWebView2::add_FrameNavigationStarting,
                [](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* args) { return args->put_Cancel(TRUE); })) ||
            FAILED(hr = Register<ICoreWebView2NewWindowRequestedEventHandler>(&ICoreWebView2::add_NewWindowRequested,
                [](ICoreWebView2*, ICoreWebView2NewWindowRequestedEventArgs* args) { return args->put_Handled(TRUE); })) ||
            FAILED(hr = Register<ICoreWebView2DownloadStartingEventHandler>(&ICoreWebView2_4::add_DownloadStarting,
                [](ICoreWebView2*, ICoreWebView2DownloadStartingEventArgs* args) {
                    const HRESULT cancel = args->put_Cancel(TRUE);
                    const HRESULT handled = args->put_Handled(TRUE);
                    return FAILED(cancel) ? cancel : handled;
                })) ||
            FAILED(hr = Register<ICoreWebView2PermissionRequestedEventHandler>(&ICoreWebView2::add_PermissionRequested,
                [](ICoreWebView2*, ICoreWebView2PermissionRequestedEventArgs* args) {
                    return args->put_State(COREWEBVIEW2_PERMISSION_STATE_DENY);
                })) ||
            FAILED(hr = Register<ICoreWebView2LaunchingExternalUriSchemeEventHandler>(
                &ICoreWebView2_18::add_LaunchingExternalUriScheme,
                [](ICoreWebView2*, ICoreWebView2LaunchingExternalUriSchemeEventArgs* args) { return args->put_Cancel(TRUE); })) ||
            FAILED(hr = Register<ICoreWebView2WebResourceRequestedEventHandler>(&ICoreWebView2::add_WebResourceRequested,
                [weak, blocked = blocked_](ICoreWebView2* sender, ICoreWebView2WebResourceRequestedEventArgs* args) -> HRESULT {
                    // A rejection is attached first, even if URI parsing or response creation subsequently fails.
                    const HRESULT deny = args->put_Response(blocked.Get());
                    if (FAILED(deny)) {
                        sender->Stop();
                        if (auto self = weak.lock()) self->Fail(L"Could not block a WebView2 request.", deny);
                        return deny;
                    }
                    if (auto self = weak.lock(); self && self->window_ && !self->failure_) {
                        try { self->Serve(args); } catch (const std::bad_alloc&) { /* Keep the preassigned rejection. */ }
                    }
                    return S_OK;
                }))) return hr;
        return web_->AddWebResourceRequestedFilterWithRequestSourceKinds(L"*", COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL);
    }

    HRESULT Respond(ICoreWebView2WebResourceRequestedEventArgs* args, int code, const wchar_t* reason,
        const wchar_t* mime, DWORD length, IStream* stream = nullptr) const {
        std::wstring headers = kHeaders;
        if (code == 405) headers += L"Allow: GET, HEAD\r\n";
        headers += L"Content-Type: ";
        headers += mime;
        headers += L"\r\nContent-Length: ";
        headers += std::to_wstring(length);
        headers += L"\r\n";
        ComPtr<ICoreWebView2WebResourceResponse> response;
        const HRESULT hr = environment_->CreateWebResourceResponse(stream, code, reason, headers.c_str(), &response);
        if (FAILED(hr) || !response) return FAILED(hr) ? hr : E_POINTER;
        return args->put_Response(response.Get());
    }

    void Serve(ICoreWebView2WebResourceRequestedEventArgs* args) const {
        ComPtr<ICoreWebView2WebResourceRequest> request;
        if (FAILED(args->get_Request(&request)) || !request) return;
        PWSTR raw = nullptr;
        const HRESULT uri = request->get_Uri(&raw);
        const TaskString url(raw, CoTaskMemFree);
        if (FAILED(uri) || !url) return;
        const std::wstring_view full(url.get());
        if (!StartsWith(full, kOrigin)) return;
        auto path = full.substr(kOrigin.size());
        path = path.substr(0, path.find_first_of(L"?#")); // Cache-busters never influence file selection.
        if (path.empty() || path.front() != L'/' || path.size() > 4096) return;
        raw = nullptr;
        const HRESULT verb = request->get_Method(&raw);
        const TaskString method(raw, CoTaskMemFree);
        if (FAILED(verb) || !method) return;
        const auto verbName = std::wstring_view(method.get());
        const bool head = verbName == L"HEAD";
        if (!head && verbName != L"GET") { Respond(args, 405, L"Method Not Allowed", L"text/plain", 0); return; }

        auto body = std::make_shared<Body>();
        const wchar_t* mime = nullptr;
        if (StartsWith(path, kClientPrefix)) {
            auto tail = path.substr(kClientPrefix.size());
            if (tail.empty() || tail.back() == L'/') return;
            std::vector<std::wstring> parts;
            while (!tail.empty()) {
                const auto sep = tail.find(L'/');
                auto name = DecodeComponent(tail.substr(0, sep));
                if (name.empty() || parts.size() >= 64) return;
                parts.push_back(std::move(name));
                if (sep == std::wstring_view::npos) break;
                tail.remove_prefix(sep + 1);
            }
            mime = ClientMime(parts.back());
            if (!mime) return;
            body->file = OpenClientFile(client_, parts, body->size);
            if (!body->file) mime = nullptr;
        } else {
            for (const auto& asset : kEmbeddedAssets) {
                if (path != asset.path) continue;
                const HRSRC res = FindResourceW(nullptr, MAKEINTRESOURCEW(asset.id), MAKEINTRESOURCEW(10)); // RT_RCDATA
                if (!res) break;
                body->size = SizeofResource(nullptr, res);
                if (!body->size || body->size > kAssetLimit) break;
                body->memory = static_cast<const BYTE*>(LockResource(LoadResource(nullptr, res)));
                if (body->memory) mime = asset.mime;
                break;
            }
        }
        if (!mime) { Respond(args, 404, L"Not Found", L"text/plain", 0); return; }
        if (head) { Respond(args, 200, L"OK", mime, body->size); return; }
        auto stream = Make<ReadStream>(body, 0);
        if (stream) Respond(args, 200, L"OK", mime, body->size, stream.Get());
    }

    const Directory client_, profile_; // Hold both physical directories for the lifetime of the host.
    const std::wstring profilePath_;
    HWND window_ = nullptr;
    bool started_ = false;
    UINT64 navigation_ = 0;
    const wchar_t* failure_ = nullptr;
    HRESULT error_ = S_OK;
    ComPtr<ICoreWebView2Environment> environment_;
    ComPtr<ICoreWebView2Controller> controller_;
    ComPtr<ICoreWebView2_22> web_;
    ComPtr<ICoreWebView2WebResourceResponse> blocked_;
};

struct Apartment {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    ~Apartment() { if (SUCCEEDED(hr)) CoUninitialize(); }
};

int Error(const wchar_t* message) {
    MessageBoxW(nullptr, message, kTitle, MB_OK | MB_ICONERROR);
    return 1;
}

std::wstring AdjacentClient() {
    std::wstring path(kPathLimit, L'\0');
    const DWORD size = GetModuleFileNameW(nullptr, path.data(), kPathLimit);
    if (!size || size >= kPathLimit) return {};
    path.resize(size);
    if (StartsWith(path, L"\\\\?\\") && IsDrivePath(std::wstring_view(path).substr(4))) path.erase(0, 4);
    const auto sep = path.find_last_of(L'\\');
    if (sep == std::wstring::npos) return {};
    path.resize(sep + 1);
    return path + L"Client";
}

int Run(HINSTANCE instance, int show) {
    const Apartment apartment;
    if (FAILED(apartment.hr)) return Error(L"Could not initialize the Windows COM apartment.");
    int argc = 0;
    const std::unique_ptr<LPWSTR, decltype(&LocalFree)> argv(CommandLineToArgvW(GetCommandLineW(), &argc), LocalFree);
    if (!argv || (argc != 1 && (argc != 3 || std::wstring_view(argv.get()[1]) != L"--client"))) {
        return Error(L"Usage: MoleHero.exe [--client <local Client directory>]\n"
            L"Without --client, the launcher uses the Client folder beside this EXE.");
    }
    auto client = OpenLocalDirectory(argc == 1 ? AdjacentClient() : argv.get()[2]);
    if (!client.handle || !HasClientSwf(client)) {
        return Error(L"No valid Client folder was found. Put Client beside the EXE, or use --client <local directory>.\n"
            L"The folder must contain a readable Client.swf; network drives, links and drive roots are not supported.");
    }
    // Do not let inherited developer overrides substitute a Runtime, profile, or browser arguments.
    for (const auto name : {L"WEBVIEW2_USER_DATA_FOLDER", L"WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
        L"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", L"WEBVIEW2_RELEASE_CHANNELS", L"WEBVIEW2_CHANNEL_SEARCH_KIND",
        L"WEBVIEW2_RELEASE_CHANNEL_PREFERENCE", L"WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER", L"WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER"}) {
        if (GetEnvironmentVariableW(name, nullptr, 0)) {
            return Error(L"Remove the WebView2 environment overrides before starting the offline launcher.");
        }
    }
    PWSTR raw = nullptr;
    const HRESULT known = SHGetKnownFolderPath(FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, nullptr, &raw);
    const TaskString local(raw, CoTaskMemFree);
    Directory base = SUCCEEDED(known) && local ? OpenLocalDirectory(local.get()) : Directory{};
    if (!base.handle) return Error(L"The Windows LocalAppData folder is not available on a local drive.");
    const auto profileName = base.path + L"\\" + kProfileName;
    if (IsAtOrBelow(profileName, client.path) || IsAtOrBelow(client.path, profileName)) {
        return Error(L"The Client folder must not overlap the launcher's LocalAppData profile.");
    }
    Directory profile{OpenPart(base.handle.get(), kProfileName, true, true), profileName};
    if (!profile.handle || !EqualPath(FinalName(profile.handle.get()), profileName)) {
        return Error(L"Could not open the separate WebView2 profile in LocalAppData.");
    }
    auto profilePath = FinalName(profile.handle.get(), VOLUME_NAME_DOS);
    if (!StartsWith(profilePath, L"\\\\?\\") || !IsDrivePath(std::wstring_view(profilePath).substr(4))) {
        return Error(L"The WebView2 profile requires a local drive path.");
    }
    profilePath.erase(0, 4);

    auto host = std::make_shared<Host>(std::move(client), std::move(profile), std::move(profilePath));
    WNDCLASSW cls{};
    cls.lpfnWndProc = Host::WindowProc;
    cls.hInstance = instance;
    cls.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512)); // IDC_ARROW
    cls.hbrBackground = reinterpret_cast<HBRUSH>(COLOR_WINDOW + 1);
    cls.lpszClassName = L"MoleHeroWebView2OfflineWindow";
    if (!RegisterClassW(&cls)) return Error(L"Could not register the launcher window.");
    const HWND hwnd = CreateWindowExW(0, cls.lpszClassName, kTitle, WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT, CW_USEDEFAULT, 1100, 760, nullptr, nullptr, instance, host.get());
    if (!hwnd) return Error(L"Could not create the launcher window.");
    ShowWindow(hwnd, show);
    host->Start();
    MSG msg{};
    BOOL got;
    while ((got = GetMessageW(&msg, nullptr, 0, 0)) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if (IsWindow(hwnd)) DestroyWindow(hwnd);
    return got < 0 ? 1 : static_cast<int>(msg.wParam);
}
} // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int show) {
    try { return Run(instance, show); }
    catch (const std::bad_alloc&) { return Error(L"There is not enough memory to start the launcher."); }
}
