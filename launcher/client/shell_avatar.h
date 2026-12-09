#pragma once

// Offline-testable processing for one original-game panel bar avatar.
// Input is the right-side strip (panel logical size 194x560) captured from
// the running game; output is a tightly cropped transparent BGRA image.
// No Win32, no file IO: the host encodes the result with WIC.
//
// Generic by construction, on three template facts only: the panel bar
// geometry is fixed (self-calibrating inner parchment rect), Flash AA
// blends linearly over the per-row parchment colour (decontamination
// inverts that blend), and the shower figure sits left while text sits
// right (component separation is purely spatial). No outfit, weapon or
// text colour is ever assumed.

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <limits>
#include <vector>

// Windows headers pulled in before this one may define min/max macros;
// this pure header must not be parsed under them.
#ifdef min
#undef min
#endif
#ifdef max
#undef max
#endif

namespace shell_avatar {

inline bool ProcessBarAvatarRgba(const uint8_t* stripRgba, uint32_t stripW, uint32_t stripH, int slot, int totalBars,
                                uint32_t& outW, uint32_t& outH, std::vector<uint8_t>& outBgra) {
    outW = 0;
    outH = 0;
    outBgra.clear();
    if (!stripRgba || stripW == 0 || stripH == 0 || slot < 0 || slot > 9 || totalBars < 1) return false;
    static constexpr double kBarX[10] = {3.5, 3.5, 4.8, 4.8, 4.8, 4.8, 4.8, 4.8, 4.8, 6.3};
    static constexpr double kBarY[10] = {5.65, 59.75, 113.85, 167.95, 222.05, 276.15, 330.25, 384.35, 438.45, 494.05};
    const double scaleX = static_cast<double>(stripW) / 194.0;
    const double scaleY = static_cast<double>(stripH) / 560.0;
    const double s = scaleY;
    const double barX = kBarX[slot];
    const double barY = kBarY[slot];
    auto lroundD = [](double v) { return static_cast<int>(std::lround(v)); };
    auto pxAt = [&](int x, int y) -> const uint8_t* {
        return stripRgba + (static_cast<size_t>(y) * stripW + static_cast<size_t>(x)) * 4;
    };
    auto distC = [](const uint8_t* p, int r, int g, int b) {
        const double dr = static_cast<double>(p[0]) - r;
        const double dg = static_cast<double>(p[1]) - g;
        const double db = static_cast<double>(p[2]) - b;
        return std::sqrt(dr * dr + dg * dg + db * db);
    };
    auto isParchmentish = [&](const uint8_t* p) {
        return distC(p, 214, 175, 124) <= 38.0 || distC(p, 235, 203, 132) <= 35.0;
    };

    // --- Self-calibrate the pure inner parchment rect ---
    // Nominal inner rect is bar-local x[7,176], y[6,53]. Sample the blank
    // band (logical x 95..165): first/last stable parchment rows give
    // innerT/innerB, geometrically skipping green+brown frame bands.
    const int sampX0 = std::clamp(lroundD((barX + 95.0) * scaleX), 0, static_cast<int>(stripW) - 1);
    const int sampX1 = std::clamp(lroundD((barX + 165.0) * scaleX), sampX0 + 1, static_cast<int>(stripW));
    auto rowParchmentFrac = [&](int y) {
        int hit = 0;
        for (int x = sampX0; x < sampX1; ++x) if (isParchmentish(pxAt(x, y))) ++hit;
        const int n = sampX1 - sampX0;
        return n > 0 ? static_cast<double>(hit) / static_cast<double>(n) : 0.0;
    };
    auto rowBrownFrac = [&](int y) {
        int hit = 0;
        for (int x = sampX0; x < sampX1; ++x) if (distC(pxAt(x, y), 148, 94, 49) <= 45.0) ++hit;
        const int n = sampX1 - sampX0;
        return n > 0 ? static_cast<double>(hit) / static_cast<double>(n) : 0.0;
    };
    // Grow outward from the bar centre and stop at the first row that
    // stops looking like parchment (or starts looking like brown frame).
    // Hard clamps at the nominal frame edges (+6/+53) make it impossible
    // to swallow the bottom brown band below the last bar, whose backdrop
    // is panel parchment rather than bar interior.
    const int midY = std::clamp(lroundD((barY + 28.0) * scaleY), 0, static_cast<int>(stripH) - 1);
    const int minTop = std::clamp(lroundD((barY + 6.0) * scaleY), 0, static_cast<int>(stripH) - 1);
    const int maxBot = std::clamp(lroundD((barY + 53.0) * scaleY), 0, static_cast<int>(stripH) - 1);
    int innerT = midY;
    for (int y = midY; y > minTop; --y) {
        if (rowParchmentFrac(y - 1) <= 0.15 || rowBrownFrac(y - 1) >= 0.15) { innerT = y; break; }
        innerT = y - 1;
    }
    int innerB = midY;
    for (int y = midY; y < maxBot; ++y) {
        if (rowParchmentFrac(y + 1) <= 0.15 || rowBrownFrac(y + 1) >= 0.12) { innerB = y; break; }
        innerB = y + 1;
    }
    innerT = std::clamp(innerT, minTop, static_cast<int>(stripH) - 1);
    innerB = std::clamp(innerB, innerT, maxBot);
    int innerL = lroundD((barX + 7.0) * scaleX);
    {
        const int scanL0 = std::clamp(lroundD((barX + 6.5) * scaleX), 0, static_cast<int>(stripW) - 1);
        const int scanL1 = std::clamp(lroundD((barX + 40.0) * scaleX), scanL0 + 1, static_cast<int>(stripW));
        const int rows = std::max(1, innerB - innerT + 1);
        for (int x = scanL0; x < scanL1; ++x) {
            int hit = 0;
            for (int y = innerT; y <= innerB; ++y) if (isParchmentish(pxAt(x, y))) ++hit;
            if (static_cast<double>(hit) / static_cast<double>(rows) > 0.5) { innerL = x; break; }
        }
    }
    const int innerR = std::clamp(lroundD((barX + 176.0) * scaleX), 0, static_cast<int>(stripW));
    innerL = std::clamp(innerL, 0, static_cast<int>(stripW) - 1);
    int x0 = innerL;
    int y0 = innerT;
    int cw = innerR - innerL;
    int ch = innerB - innerT + 1;
    if (cw < lroundD(40.0 * scaleX) || ch < lroundD(30.0 * scaleY)) {
        x0 = std::clamp(lroundD((barX + 7.0) * scaleX), 0, static_cast<int>(stripW) - 1);
        y0 = std::clamp(lroundD((barY + 6.0) * scaleY), 0, static_cast<int>(stripH) - 1);
        cw = lroundD(169.0 * scaleX);
        ch = lroundD(48.0 * scaleY);
    }
    cw = std::min(cw, static_cast<int>(stripW) - x0);
    ch = std::min(ch, static_cast<int>(stripH) - y0);
    if (cw <= 0 || ch <= 0) return false;
    // Unified text boundary in inner-rect relative coordinates: the
    // shower figure lives at x_rel < 96, all bar text at x_rel >= 96.
    const int textCutX = std::clamp(lroundD(96.0 * static_cast<double>(cw) / 170.0), 0, cw);
    const int textCutY = std::clamp(lroundD(44.0 * static_cast<double>(ch) / 48.0), 0, ch);

    const int total = cw * ch;
    std::vector<uint8_t> fgRgb(static_cast<size_t>(total) * 3, 0);
    for (int y = 0; y < ch; ++y) {
        for (int x = 0; x < cw; ++x) {
            const uint8_t* p = pxAt(x0 + x, y0 + y);
            uint8_t* o = &fgRgb[(static_cast<size_t>(y) * static_cast<size_t>(cw) + static_cast<size_t>(x)) * 3];
            o[0] = p[0]; o[1] = p[1]; o[2] = p[2];
        }
    }
    auto fgAt = [&](int x, int y) -> const uint8_t* {
        return &fgRgb[(static_cast<size_t>(y) * static_cast<size_t>(cw) + static_cast<size_t>(x)) * 3];
    };
    auto fgMut = [&](int x, int y) -> uint8_t* {
        return &fgRgb[(static_cast<size_t>(y) * static_cast<size_t>(cw) + static_cast<size_t>(x)) * 3];
    };

    // --- Per-row parchment colour C_bg[y] (median of near-parchment px) ---
    std::vector<std::array<int, 3>> rowBg(static_cast<size_t>(ch));
    {
        std::vector<int> rs, gs, bs;
        const int minSamples = std::max(4, cw / 20);
        const int topBand = lroundD(3.0 * s);
        for (int y = 0; y < ch; ++y) {
            rs.clear(); gs.clear(); bs.clear();
            for (int x = 0; x < cw; ++x) {
                const uint8_t* p = fgAt(x, y);
                if (distC(p, 214, 175, 124) <= 45.0 || distC(p, 235, 203, 132) <= 40.0) {
                    rs.push_back(p[0]); gs.push_back(p[1]); bs.push_back(p[2]);
                }
            }
            if (static_cast<int>(rs.size()) >= minSamples) {
                auto median = [](std::vector<int>& v) {
                    const size_t mid = v.size() / 2;
                    std::nth_element(v.begin(), v.begin() + static_cast<std::ptrdiff_t>(mid), v.end());
                    return v[mid];
                };
                rowBg[static_cast<size_t>(y)] = {median(rs), median(gs), median(bs)};
            } else if (y < topBand) {
                rowBg[static_cast<size_t>(y)] = {235, 203, 132};
            } else {
                rowBg[static_cast<size_t>(y)] = {214, 175, 124};
            }
        }
    }
    auto distToBg = [&](const uint8_t* p, int y) {
        const auto& c = rowBg[static_cast<size_t>(y)];
        return distC(p, c[0], c[1], c[2]);
    };

    // --- Edge flood: 4-neighbour over near-row-parchment pixels ---
    // No bottom-middle seeds: the torso/collar exits through the bottom.
    std::vector<uint8_t> background(static_cast<size_t>(total), 0);
    {
        std::vector<int> stack;
        auto pushIfBg = [&](int x, int y) {
            const int idx = y * cw + x;
            if (background[static_cast<size_t>(idx)]) return;
            if (distToBg(fgAt(x, y), y) > 40.0) return;
            background[static_cast<size_t>(idx)] = 1;
            stack.push_back(idx);
        };
        const int corner = std::max(1, lroundD(8.0 * s));
        for (int x = 0; x < cw; ++x) pushIfBg(x, 0);
        for (int y = 0; y < ch; ++y) { pushIfBg(0, y); pushIfBg(cw - 1, y); }
        for (int x = 0; x < cw && x < corner; ++x) pushIfBg(x, ch - 1);
        for (int x = std::max(0, cw - corner); x < cw; ++x) pushIfBg(x, ch - 1);
        // Text zone (inner-relative x>=96, y<=44): pre-clear and seed the
        // flood from glyph pixels so leaked strokes drain immediately.
        for (int y = 0; y < ch && y <= textCutY; ++y) {
            for (int x = textCutX; x < cw; ++x) {
                const int idx = y * cw + x;
                if (!background[static_cast<size_t>(idx)]) {
                    background[static_cast<size_t>(idx)] = 1;
                    stack.push_back(idx);
                }
            }
        }
        while (!stack.empty()) {
            const int idx = stack.back();
            stack.pop_back();
            const int cx = idx % cw;
            const int cy = idx / cw;
            if (cx > 0) pushIfBg(cx - 1, cy);
            if (cx + 1 < cw) pushIfBg(cx + 1, cy);
            if (cy > 0) pushIfBg(cx, cy - 1);
            if (cy + 1 < ch) pushIfBg(cx, cy + 1);
        }
    }
    std::vector<uint8_t> alpha(static_cast<size_t>(total), 0);
    for (int i = 0; i < total; ++i) alpha[static_cast<size_t>(i)] = background[static_cast<size_t>(i)] ? 0 : 255;

    // --- Spatial component separation (no colour assumptions) ---
    struct Comp {
        int area = 0;
        double cx = 0.0, cy = 0.0;
        int minX = 0, minY = 0, maxX = 0, maxY = 0;
        bool touchesEdge = false;
    };
    std::vector<int> label(static_cast<size_t>(total), -1);
    std::vector<Comp> comps;
    {
        std::vector<int> queue;
        for (int start = 0; start < total; ++start) {
            if (alpha[static_cast<size_t>(start)] == 0 || label[static_cast<size_t>(start)] >= 0) continue;
            const int id = static_cast<int>(comps.size());
            Comp comp;
            comp.minX = comp.maxX = start % cw;
            comp.minY = comp.maxY = start / cw;
            double sumX = 0.0, sumY = 0.0;
            queue.clear();
            queue.push_back(start);
            label[static_cast<size_t>(start)] = id;
            size_t head = 0;
            while (head < queue.size()) {
                const int idx = queue[head++];
                const int cx = idx % cw;
                const int cy = idx / cw;
                ++comp.area;
                sumX += cx; sumY += cy;
                comp.minX = std::min(comp.minX, cx); comp.maxX = std::max(comp.maxX, cx);
                comp.minY = std::min(comp.minY, cy); comp.maxY = std::max(comp.maxY, cy);
                if (cx == 0 || cy == 0 || cx == cw - 1) comp.touchesEdge = true;
                for (int dy = -1; dy <= 1; ++dy) {
                    for (int dx = -1; dx <= 1; ++dx) {
                        if (dx == 0 && dy == 0) continue;
                        const int nx = cx + dx;
                        const int ny = cy + dy;
                        if (nx < 0 || ny < 0 || nx >= cw || ny >= ch) continue;
                        const int nidx = ny * cw + nx;
                        if (alpha[static_cast<size_t>(nidx)] == 0 || label[static_cast<size_t>(nidx)] >= 0) continue;
                        label[static_cast<size_t>(nidx)] = id;
                        queue.push_back(nidx);
                    }
                }
            }
            comp.cx = sumX / std::max(1, comp.area);
            comp.cy = sumY / std::max(1, comp.area);
            comps.push_back(comp);
        }
    }
    if (comps.empty()) return false;
    int largest = 0;
    for (int i = 1; i < static_cast<int>(comps.size()); ++i) {
        if (comps[static_cast<size_t>(i)].area > comps[static_cast<size_t>(largest)].area) largest = i;
    }
    int mainId = largest;
    {
        int bestLeftArea = 0;
        for (int i = 0; i < static_cast<int>(comps.size()); ++i) {
            const Comp& c = comps[static_cast<size_t>(i)];
            if (c.cx < cw * 0.62 && c.area > bestLeftArea) { bestLeftArea = c.area; mainId = i; }
        }
        if (bestLeftArea == 0) mainId = largest;
    }
    {
        const Comp& mc = comps[static_cast<size_t>(mainId)];
        const int expand = lroundD(12.0 * s);
        const int minArea = std::max(16, lroundD(20.0 * s * s));
        const int textZoneX = textCutX;
        std::vector<uint8_t> keep(comps.size(), 0);
        keep[static_cast<size_t>(mainId)] = 1;
        for (int id = 0; id < static_cast<int>(comps.size()); ++id) {
            if (id == mainId) continue;
            const Comp& c = comps[static_cast<size_t>(id)];
            const bool nearMain = c.cx >= mc.minX - expand && c.cx <= mc.maxX + expand &&
                                  c.cy >= mc.minY - expand && c.cy <= mc.maxY + expand;
            if (c.area >= minArea && !c.touchesEdge && c.cx < textZoneX && nearMain)
                keep[static_cast<size_t>(id)] = 1;
        }
        for (int i = 0; i < total; ++i) {
            const int id = label[static_cast<size_t>(i)];
            if (id >= 0 && !keep[static_cast<size_t>(id)]) alpha[static_cast<size_t>(i)] = 0;
        }
    }

    // Hard spatial cut at the shower/text boundary (fixed template
    // geometry): glyphs touching the figure merge into the main
    // component, so component rules alone cannot separate them.
    {
        for (int y = 0; y < ch; ++y) {
            for (int x = textCutX; x < cw; ++x) alpha[static_cast<size_t>(y * cw + x)] = 0;
        }
    }
    // --- Template green fringe cleanup (snapshot passes) ---
    {
        const int topRows = lroundD(6.0 * s);
        const int sideCols = lroundD(6.0 * s);
        for (int pass = 0; pass < 8; ++pass) {
            const std::vector<uint8_t> before = alpha;
            bool clearedAny = false;
            for (int y = 0; y < ch; ++y) {
                for (int x = 0; x < cw; ++x) {
                    if (!(y <= topRows || y >= ch - 1 - topRows || x <= sideCols || x >= cw - 1 - sideCols)) continue;
                    const int idx = y * cw + x;
                    if (before[static_cast<size_t>(idx)] == 0) continue;
                    const bool adjTransparent =
                        (x > 0 && before[static_cast<size_t>(idx - 1)] == 0) ||
                        (x + 1 < cw && before[static_cast<size_t>(idx + 1)] == 0) ||
                        (y > 0 && before[static_cast<size_t>(idx - cw)] == 0) ||
                        (y + 1 < ch && before[static_cast<size_t>(idx + cw)] == 0);
                    if (!adjTransparent) continue;
                    const uint8_t* p = fgAt(x, y);
                    if (distC(p, 130, 255, 127) <= 70.0 || (p[1] > p[0] + 20 && p[1] > p[2] + 20 && p[1] > 135)) {
                        alpha[static_cast<size_t>(idx)] = 0;
                        clearedAny = true;
                    }
                }
            }
            if (!clearedAny) break;
        }
    }

    // --- Colour decontamination (alpha matting on the edge band) ---
    // Flash blends fg over C_bg: obs = a*fg + (1-a)*bg. For edge pixels
    // a = dist(obs,bg)/72 estimates coverage; invert for true fg colour.
    // BFS layer distance from transparency is computed on a snapshot.
    {
        const int band = std::max(2, lroundD(2.0 * s));
        const std::vector<uint8_t> snap = alpha;
        std::vector<int> distArr(static_cast<size_t>(total), -1);
        std::vector<int> queue;
        for (int i = 0; i < total; ++i) {
            if (snap[static_cast<size_t>(i)] == 0) { distArr[static_cast<size_t>(i)] = 0; queue.push_back(i); }
        }
        size_t qhead = 0;
        while (qhead < queue.size()) {
            const int idx = queue[qhead++];
            const int d = distArr[static_cast<size_t>(idx)];
            if (d >= band) continue;
            const int cx = idx % cw;
            const int cy = idx / cw;
            const int nb[4] = {cx > 0 ? idx - 1 : -1, cx + 1 < cw ? idx + 1 : -1,
                               cy > 0 ? idx - cw : -1, cy + 1 < ch ? idx + cw : -1};
            for (int k = 0; k < 4; ++k) {
                const int nidx = nb[k];
                if (nidx < 0 || distArr[static_cast<size_t>(nidx)] >= 0) continue;
                if (snap[static_cast<size_t>(nidx)] == 0) continue;
                distArr[static_cast<size_t>(nidx)] = d + 1;
                queue.push_back(nidx);
            }
        }
        for (int y = 0; y < ch; ++y) {
            const auto& bgC = rowBg[static_cast<size_t>(y)];
            for (int x = 0; x < cw; ++x) {
                const int idx = y * cw + x;
                if (snap[static_cast<size_t>(idx)] == 0) continue;
                const int d = distArr[static_cast<size_t>(idx)];
                if (d < 1 || d > band) continue;
                const uint8_t* p = fgAt(x, y);
                const double distLow = distToBg(p, y);
                if (!(d == 1 || distLow < 58.0)) continue;
                if (distLow >= 72.0) continue;
                const double a = std::clamp(distLow / 72.0, 0.0, 1.0);
                if (a < 0.04) {
                    alpha[static_cast<size_t>(idx)] = 0;
                    continue;
                }
                uint8_t* o = fgMut(x, y);
                for (int c = 0; c < 3; ++c) {
                    const double fg = (static_cast<double>(p[c]) - (1.0 - a) * bgC[static_cast<size_t>(c)]) / a;
                    o[c] = static_cast<uint8_t>(std::clamp(std::lround(fg), 0L, 255L));
                }
                alpha[static_cast<size_t>(idx)] = static_cast<uint8_t>(std::lround(a * 255.0));
            }
        }
    }

    // Post-matting fringe sweep: parchment blending hides frame-green
    // saturation before inversion, so pixels that only become strongly
    // green after decontamination are frame AA remnants. Border bands
    // only, snapshot passes, adjacent-to-transparent only.
    {
        const int band = lroundD(6.0 * s);
        const int bandTL = lroundD(14.0 * s);
        for (int pass = 0; pass < 4; ++pass) {
            const std::vector<uint8_t> before = alpha;
            bool clearedAny = false;
            for (int y = 0; y < ch; ++y) {
                for (int x = 0; x < cw; ++x) {
                    if (!(y <= bandTL || y >= ch - 1 - band || x <= bandTL || x >= cw - 1 - band) && before[static_cast<size_t>(y * cw + x)] >= 32) continue;
                    const int idx = y * cw + x;
                    if (before[static_cast<size_t>(idx)] == 0 || before[static_cast<size_t>(idx)] >= 200) continue;
                    const bool adjTransparent =
                        (x > 0 && before[static_cast<size_t>(idx - 1)] == 0) ||
                        (x + 1 < cw && before[static_cast<size_t>(idx + 1)] == 0) ||
                        (y > 0 && before[static_cast<size_t>(idx - cw)] == 0) ||
                        (y + 1 < ch && before[static_cast<size_t>(idx + cw)] == 0);
                    // Near-transparent fringe pixels carry no visible
                    // coverage worth keeping; adjacency is moot for them.
                    if (!adjTransparent && before[static_cast<size_t>(idx)] >= 32) continue;
                    const uint8_t* p = fgAt(x, y);
                    if (distC(p, 130, 255, 127) <= 70.0 || (p[1] > p[0] + 20 && p[1] > p[2] + 20 && p[1] > 135)) {
                        alpha[static_cast<size_t>(idx)] = 0;
                        clearedAny = true;
                    }
                }
            }
            if (!clearedAny) break;
        }
    }
    // Fill enclosed pinholes (e.g. cleared fringe pixels surrounded by
    // figure): transparent-class pixels unreachable from the border take
    // the mean colour of their filled neighbours.
    {
        std::vector<uint8_t> seen(static_cast<size_t>(total), 0);
        std::vector<int> stack;
        auto pushSeen = [&](int x, int y) {
            const int idx = y * cw + x;
            if (seen[static_cast<size_t>(idx)] || alpha[static_cast<size_t>(idx)] >= 16) return;
            seen[static_cast<size_t>(idx)] = 1;
            stack.push_back(idx);
        };
        for (int x = 0; x < cw; ++x) { pushSeen(x, 0); pushSeen(x, ch - 1); }
        for (int y = 0; y < ch; ++y) { pushSeen(0, y); pushSeen(cw - 1, y); }
        while (!stack.empty()) {
            const int idx = stack.back();
            stack.pop_back();
            const int cx = idx % cw;
            const int cy = idx / cw;
            if (cx > 0) pushSeen(cx - 1, cy);
            if (cx + 1 < cw) pushSeen(cx + 1, cy);
            if (cy > 0) pushSeen(cx, cy - 1);
            if (cy + 1 < ch) pushSeen(cx, cy + 1);
        }
        for (int pass = 0; pass < 32; ++pass) {
            bool changed = false;
            for (int y = 0; y < ch; ++y) {
                for (int x = 0; x < cw; ++x) {
                    const int idx = y * cw + x;
                    if (seen[static_cast<size_t>(idx)] || alpha[static_cast<size_t>(idx)] >= 16) continue;
                    long sr = 0, sg = 0, sb = 0;
                    int cnt = 0;
                    const int nb[4] = {x > 0 ? idx - 1 : -1, x + 1 < cw ? idx + 1 : -1, y > 0 ? idx - cw : -1, y + 1 < ch ? idx + cw : -1};
                    for (int k = 0; k < 4; ++k) {
                        const int nidx = nb[k];
                        if (nidx < 0 || alpha[static_cast<size_t>(nidx)] < 16) continue;
                        const uint8_t* np = &fgRgb[static_cast<size_t>(nidx) * 3];
                        sr += np[0]; sg += np[1]; sb += np[2]; ++cnt;
                    }
                    if (!cnt) continue;
                    uint8_t* o = fgMut(x, y);
                    o[0] = static_cast<uint8_t>(sr / cnt);
                    o[1] = static_cast<uint8_t>(sg / cnt);
                    o[2] = static_cast<uint8_t>(sb / cnt);
                    alpha[static_cast<size_t>(idx)] = 255;
                    changed = true;
                }
            }
            if (!changed) break;
        }
    }
    // --- Quality gate + smart tight crop ---
    size_t fg16 = 0;
    double sum = 0.0, sumsq = 0.0;
    size_t varCount = 0;
    int minX = cw, minY = ch, maxX = -1, maxY = -1;
    for (int y = 0; y < ch; ++y) {
        for (int x = 0; x < cw; ++x) {
            const int idx = y * cw + x;
            if (alpha[static_cast<size_t>(idx)] < 16) continue;
            ++fg16;
            minX = std::min(minX, x); maxX = std::max(maxX, x);
            minY = std::min(minY, y); maxY = std::max(maxY, y);
            if (alpha[static_cast<size_t>(idx)] > 128) {
                const uint8_t* p = fgAt(x, y);
                const double lum = 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
                sum += lum; sumsq += lum * lum; ++varCount;
            }
        }
    }
    const double ratio = total > 0 ? static_cast<double>(fg16) / static_cast<double>(total) : 0.0;
    double variance = 0.0;
    if (varCount) {
        const double mean = sum / static_cast<double>(varCount);
        variance = sumsq / static_cast<double>(varCount) - mean * mean;
    }
    if (fg16 == 0 || ratio < 0.08 || ratio > 0.95 || variance < 80.0) return false;
    const int marginX = std::max(1, lroundD(1.0 * s));
    const int topMargin = (minY <= lroundD(2.0 * s)) ? 0 : marginX;
    const int botMargin = (maxY >= ch - 1 - lroundD(2.0 * s)) ? 0 : marginX;
    const int outMinX = std::max(0, minX - marginX);
    const int outMaxX = std::min(cw - 1, maxX + marginX);
    const int outMinY = std::max(0, minY - topMargin);
    const int outMaxY = std::min(ch - 1, maxY + botMargin);
    const int tightW = outMaxX - outMinX + 1;
    const int tightH = outMaxY - outMinY + 1;
    outBgra.assign(static_cast<size_t>(tightW) * static_cast<size_t>(tightH) * 4, 0);
    for (int y = 0; y < tightH; ++y) {
        for (int x = 0; x < tightW; ++x) {
            const int cx = outMinX + x;
            const int cy = outMinY + y;
            const uint8_t* p = fgAt(cx, cy);
            uint8_t* out = &outBgra[(static_cast<size_t>(y) * static_cast<size_t>(tightW) + static_cast<size_t>(x)) * 4];
            out[0] = p[2];
            out[1] = p[1];
            out[2] = p[0];
            out[3] = alpha[static_cast<size_t>(cy * cw + cx)];
        }
    }
    outW = static_cast<uint32_t>(tightW);
    outH = static_cast<uint32_t>(tightH);
    return true;
}

}  // namespace shell_avatar
