#include "../shell_paths.h"
#include <filesystem>
#include <iostream>
#include <string>

namespace fs = std::filesystem;

int wmain(int argc, wchar_t** argv) {
    if (argc != 3) { std::cerr << "usage: shell_paths_test <new-test-directory> <junction-fixture>\n"; return 2; }
    const fs::path root = fs::absolute(argv[1]), game = root / L"game", movie = game / L"Client.swf", safeSaves = root / L"saves";
    std::error_code ec;
    if (fs::exists(root, ec) || ec || !fs::create_directories(game, ec) || ec) { std::cerr << "cannot prepare test directory\n"; return 2; }

    int fail = 0;
    auto check = [&](bool ok, const char* name) { std::cout << (ok ? "PASS " : "FAIL ") << name << '\n'; if (!ok) ++fail; };
    auto getEnv = []() {
        wchar_t buf[32768]{};
        const DWORD n = GetEnvironmentVariableW(L"WEBVIEW2_USER_DATA_FOLDER", buf, 32768);
        return n > 0 && n < 32768 ? fs::path(buf) : fs::path{};
    };
    auto run = [&](const char* name, const fs::path& sel, const fs::path& st, const fs::path& sv, bool exp) {
        std::wstring err;
        SetEnvironmentVariableW(L"WEBVIEW2_USER_DATA_FOLDER", game.c_str());
        const bool ok = shell_paths::PrepareShellProfile(sel, st, sv, err);
        check(ok == exp && (ok || !err.empty()), name);
        check(fs::exists(st / L"webview2") == exp, "profile created only on success");
        check(getEnv() == (exp ? st / L"webview2" : game), "profile environment changed only on success");
    };

    const auto fut = root / L"future" / L"profile";
    check(shell_paths::IsExpectedProfile(fut.c_str(), fut), "uncreated profile accepted");
    check(!shell_paths::IsExpectedProfile((root / L"other-profile").c_str(), fut), "different uncreated profile rejected");
    check(!shell_paths::IsExpectedProfile(nullptr, fut), "null profile rejected");
    check(!shell_paths::SameOrInside(L"C:\\game\\Client.swf", L""), "SameOrInside empty parent rejected");
    check(!shell_paths::SameOrInside(L"", L"C:\\game"), "SameOrInside empty path rejected");
    check(shell_paths::SameOrInside(L"C:\\game\\sub", L"C:\\game"), "SameOrInside child accepted");
    check(!shell_paths::SameOrInside(L"C:\\game-other", L"C:\\game"), "SameOrInside sibling prefix rejected");

    struct Case { const char* name; fs::path sel, st, sv; bool exp; };
    const Case cases[] = {
        {"state equals game", movie, game, safeSaves, false},
        {"state equals game with different case", movie, root / L"GAME", safeSaves, false},
        {"state below game", movie, game / L"state", safeSaves, false},
        {"state above game", movie, root, safeSaves, false},
        {"saves below game", movie, root / L"state-save-check", game / L"saves", false},
        {"saves above game", movie, root / L"state-parent-save", root, false},
        {"missing game directory", root / L"missing" / L"Client.swf", root / L"state-missing", safeSaves, false},
        {"separate sibling paths", movie, root / L"game-other", safeSaves, true},
        {"separate non-existing paths", movie, root / L"data" / L"state", safeSaves, true},
    };
    for (const auto& c : cases) run(c.name, c.sel, c.st, c.sv, c.exp);

    const fs::path lr = fs::absolute(argv[2]), lg = lr / L"game", ls = lr / L"state";
    check(shell_paths::IsExpectedProfile((ls / L"webview2").c_str(), lg), "profile identity resolves directory junction");
    std::wstring linkErr;
    SetEnvironmentVariableW(L"WEBVIEW2_USER_DATA_FOLDER", safeSaves.c_str());
    check(!shell_paths::PrepareShellProfile(lg / L"Client.swf", ls, lr / L"saves", linkErr) && !linkErr.empty(), "profile junction into game rejected");
    check(getEnv() == safeSaves, "profile junction rejection preserves environment");
    check(fs::is_empty(lg), "junction target remains untouched");

    // `--graphics` override: default "auto" (Vulkan first, automatic DX12/GL
    // fallback), whitelist only, never a raw passthrough.
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", nullptr);
    check(shell_paths::GraphicsBackend() == L"auto", "graphics defaults to auto");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"dx12");
    check(shell_paths::GraphicsBackend() == L"dx12", "graphics accepts dx12");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"vulkan");
    check(shell_paths::GraphicsBackend() == L"vulkan", "graphics accepts vulkan");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L" AUTO ");
    check(shell_paths::GraphicsBackend() == L"auto", "graphics trims and lowercases auto");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"Default");
    check(shell_paths::GraphicsBackend() == L"default", "graphics accepts default");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"gl");
    check(shell_paths::GraphicsBackend() == L"gl", "graphics accepts gl");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"metal");
    check(shell_paths::GraphicsBackend() == L"auto", "graphics rejects metal");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"");
    check(shell_paths::GraphicsBackend() == L"auto", "graphics ignores empty value");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"   ");
    check(shell_paths::GraphicsBackend() == L"auto", "graphics ignores blank value");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", L"vulkan; rm -rf");
    check(shell_paths::GraphicsBackend() == L"auto", "graphics rejects injected value");
    SetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", nullptr);
    check(!fs::exists(game / L"webview2") && !fs::exists(game / L"state") && !fs::exists(game / L"saves"), "game directory remains untouched");
    fs::remove_all(root, ec);
    check(!ec, "temporary test files removed");
    return fail ? 1 : 0;
}
