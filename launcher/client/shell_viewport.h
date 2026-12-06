#pragma once

#include <windows.h>
#include <algorithm>
#include <cmath>
#include <istream>

struct ShellViewport {
    double x = 0, y = 0, width = 0, height = 0, dpr = 0;
    RECT rect{};
};

// The stream is positioned after the "viewport" message kind.
inline bool ParseShellViewport(std::wistream& input, const RECT& bounds, ShellViewport& result) {
    ShellViewport viewport;
    if (!(input >> viewport.x >> viewport.y >> viewport.width >> viewport.height >> viewport.dpr)) return false;
    input >> std::ws;
    if (!input.eof() || !std::isfinite(viewport.x) || !std::isfinite(viewport.y) ||
        !std::isfinite(viewport.width) || !std::isfinite(viewport.height) || !std::isfinite(viewport.dpr) ||
        viewport.x < 0 || viewport.y < 0 || viewport.width < 16 || viewport.height < 16 ||
        viewport.dpr < 0.5 || viewport.dpr > 8 || viewport.x > 10000 || viewport.y > 10000 ||
        viewport.width > 10000 || viewport.height > 10000 ||
        bounds.right < bounds.left || bounds.bottom < bounds.top) return false;
    const auto coordinate = [](double value) { return static_cast<LONG>(std::lround(value)); };
    const LONG left = std::clamp(bounds.left + coordinate(viewport.x * viewport.dpr), bounds.left, bounds.right);
    const LONG top = std::clamp(bounds.top + coordinate(viewport.y * viewport.dpr), bounds.top, bounds.bottom);
    const LONG right = std::clamp(bounds.left + coordinate((viewport.x + viewport.width) * viewport.dpr), left, bounds.right);
    const LONG bottom = std::clamp(bounds.top + coordinate((viewport.y + viewport.height) * viewport.dpr), top, bounds.bottom);
    if (right - left < 16 || bottom - top < 16) return false;
    viewport.rect = RECT{left, top, right, bottom};
    result = viewport;
    return true;
}
