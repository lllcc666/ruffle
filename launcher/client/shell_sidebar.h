#pragma once

#include <windows.h>
#include <algorithm>
#include <cstdlib>

// Single source of truth for sidebar geometry (CSS/DIP units at 96 DPI).
// Expanded client width = left padding 10 + panel 330 + gap 10 + game
// viewport 990 + right padding 10; collapsing shrinks the window by the
// sidebar delta (panel 330 + gap 10) so the game viewport never resizes.
constexpr int kSidebarDeltaW = 340;
constexpr int kExpandedClientW = 1350;
constexpr int kCollapsedClientW = 1010;
static_assert(kExpandedClientW - kCollapsedClientW == kSidebarDeltaW);

// 2-physical-pixel dead zone: swallow rounding jitter so the game
// viewport and child surface never churn a pixel at a time.
inline bool RectWithinDeadZone(const RECT& a, const RECT& b, int tol = 2) {
    return std::abs(a.left - b.left) <= tol && std::abs(a.top - b.top) <= tol &&
           std::abs(a.right - b.right) <= tol && std::abs(a.bottom - b.bottom) <= tol;
}

struct SidebarTransition {
    int baseCollapsedW;
    int targetW;
    int targetX;
};

// Pure sidebar width transition. The collapsed base width is re-derived
// from the current window width whenever no animation is running (never
// from a stale cached base), and hardMinCollapsedW is only a safety floor
// for the collapsed width itself -- targetW is never truncated, so a
// narrow window (< 860 CSS px) round-trips collapse/expand exactly.
inline SidebarTransition ComputeSidebarTransition(int curX, int curW, bool prevOpen, bool open, bool animRunning, int prevBaseCollapsedW, int deltaPx, int hardMinCollapsedW, bool hasWorkArea, int workLeft, int workRight) {
    int baseCollapsedW = prevBaseCollapsedW;
    if (!animRunning) {
        baseCollapsedW = prevOpen ? (std::max)(hardMinCollapsedW, curW - deltaPx)
                                  : (std::max)(hardMinCollapsedW, curW);
    } else if (baseCollapsedW < hardMinCollapsedW) {
        baseCollapsedW = hardMinCollapsedW;
    }
    const int targetW = open ? (baseCollapsedW + deltaPx) : baseCollapsedW;
    int targetX = curX;
    if (hasWorkArea) {
        if (curX + targetW > workRight) targetX = (std::max)(workRight - targetW, workLeft);
        if (targetX < workLeft) targetX = workLeft;
    }
    return SidebarTransition{baseCollapsedW, targetW, targetX};
}

struct RestoreZoomTarget {
    bool needsAdjust;
    int targetX;
    int targetW;
};

// Sidebar state changed while maximized: restore must re-apply the delta
// in the direction of the change so the game viewport returns to its
// exact pre-maximize size. Unchanged state needs no adjustment.
inline RestoreZoomTarget ComputeRestoreFromZoomTarget(int curX, int curW, bool openBeforeZoom, bool openNow, int deltaPx, int hardMinCollapsedW, bool hasWorkArea, int workLeft, int workRight) {
    if (openNow == openBeforeZoom) return RestoreZoomTarget{false, curX, curW};
    const int targetW = (!openBeforeZoom && openNow)
        ? (curW + deltaPx)
        : (std::max)(hardMinCollapsedW, curW - deltaPx);
    int targetX = curX;
    if (hasWorkArea) {
        if (curX + targetW > workRight) targetX = (std::max)(workRight - targetW, workLeft);
        if (targetX < workLeft) targetX = workLeft;
    }
    return RestoreZoomTarget{true, targetX, targetW};
}
