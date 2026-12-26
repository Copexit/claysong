// mesh_clip_cull.h MeshClipCull::Outside (the fallback's exact clip cull, RX_VK_W112_MESH_CLIP_CULL + live RX_VK_MESH_CLIP_CULL)
// against a sampled clip volume: a culled triangle must have no homogeneous point with w > 0, |x| <= w, |y| <= w.
// Run: g++ -std=c++17 -O1 -Wall -Wextra -Werror -I gpu/vk/eden tests/mesh_clip_cull_test.cpp -o /tmp/mcc && /tmp/mcc
#include "shader_recompiler/backend/spirv/mesh_clip_cull.h"

#include <cmath>
#include <cstdio>
#include <random>

using Shader::Backend::SPIRV::MeshClipCull::Outside;
using Tri = float[3][4];

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) failed++, printf("FAIL: %s\n", what);
}

// Any sampled convex combination inside the x/y clip volume (z left free: depth clamp, either depth range).
static bool any_inside(const Tri& t) {
    const int n = 48;
    for (int i = 0; i <= n; i++)
        for (int j = 0; i + j <= n; j++) {
            const double a = (double)i / n, b = (double)j / n, c = 1.0 - a - b;
            double q[4];
            for (int k = 0; k < 4; k++) q[k] = a * t[0][k] + b * t[1][k] + c * t[2][k];
            if (q[3] > 0 && std::fabs(q[0]) <= q[3] && std::fabs(q[1]) <= q[3]) return true;
        }
    return false;
}

int main() {
    // fully inside, large z either side of [0,1] and [-1,1]: z never culls
    {
        Tri t = {{0, 0, 5, 1}, {0.5f, 0, -5, 1}, {0, 0.5f, 0.5f, 1}};
        check(!Outside(t), "inside with z outside both depth ranges kept");
    }
    // all left of x = -w, w > 0
    {
        Tri t = {{-2, 0, 0, 1}, {-3, 1, 0, 1}, {-1.5f, -1, 0, 1}};
        check(Outside(t), "all three left of -w culled");
    }
    // one vertex exactly on the plane x = -w: inside, kept
    {
        Tri t = {{-1, 0, 0, 1}, {-3, 1, 0, 1}, {-2, -1, 0, 1}};
        check(!Outside(t), "on-plane vertex kept");
    }
    // all on the plane: kept (strict test)
    {
        Tri t = {{-1, 0, 0, 1}, {-2, 1, 0, 2}, {-3, -1, 0, 3}};
        check(!Outside(t), "all on-plane kept");
    }
    // outside different planes (left, right, top): the triangle crosses the view, kept
    {
        Tri t = {{-5, 0, 0, 1}, {5, 0, 0, 1}, {0, 5, 0, 1}};
        check(!Outside(t), "straddling triangle kept");
        check(any_inside(t), "straddling triangle has inside points (oracle sanity)");
    }
    // all w < 0
    {
        Tri t = {{0, 0, 0, -1}, {0.1f, 0, 0, -2}, {0, 0.1f, 0, -0.5f}};
        check(Outside(t), "all w < 0 culled");
    }
    // all w == 0 (and -0.0)
    {
        Tri t = {{0, 0, 0, 0}, {1, 0, 0, -0.0f}, {0, 1, 0, 0}};
        check(Outside(t), "all w == 0 culled");
    }
    // mixed w signs, one w > 0 vertex inside: kept
    {
        Tri t = {{0, 0, 0, 1}, {0, 0, 0, -1}, {0.2f, 0, 0, -1}};
        check(!Outside(t), "w crossing zero with an inside vertex kept");
    }
    // mixed w signs, all x < -w: exact for any w, culled
    {
        Tri t = {{-2, 0, 0, 1}, {-1, 0, 0, -3}, {-5, 0.5f, 0, 2}};
        check(Outside(t), "mixed w, all x + w < 0 culled");
        check(!any_inside(t), "mixed w, all x + w < 0: oracle agrees");
    }
    // NaN never culls
    {
        Tri t = {{NAN, 0, 0, 1}, {-3, 0, 0, 1}, {-3, 1, 0, 1}};
        check(!Outside(t), "NaN kept");
    }
    // y flip (the viewport's negative height) and x mirror: same answer
    // random triangles: every cull agrees with the oracle (never culls a visible triangle)
    std::mt19937 rng(12345);
    std::uniform_real_distribution<float> u(-4.0f, 4.0f);
    int culled = 0;
    for (int it = 0; it < 20000; it++) {
        Tri t, f;
        for (int v = 0; v < 3; v++)
            for (int k = 0; k < 4; k++) t[v][k] = u(rng);
        if (it & 1)
            for (int v = 0; v < 3; v++) t[v][3] = std::fabs(t[v][3]) + 0.01f;  // half the set with w > 0
        for (int v = 0; v < 3; v++) f[v][0] = -t[v][0], f[v][1] = -t[v][1], f[v][2] = t[v][2], f[v][3] = t[v][3];
        const bool o = Outside(t);
        culled += o;
        if (o && any_inside(t)) {
            check(false, "random: culled a triangle with inside points");
            break;
        }
        if (o != Outside(f)) {
            check(false, "random: x/y mirror changed the answer");
            break;
        }
    }
    check(culled > 2000, "random: the test culls a fair share (not vacuous)");
    printf("%s (%d of 20000 random triangles culled)\n", failed ? "FAILED" : "ok", culled);
    return failed ? 1 : 0;
}
