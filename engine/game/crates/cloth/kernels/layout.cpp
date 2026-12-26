/* The kernels' interface structs as this compiler lays them out: (size, offset of the last field) of each, in the order
   of src/ffi.rs's rust_layout, which its test holds the Rust structs to. */
#include <stddef.h>
#include <stdint.h>
#include "cloth_aabb.h"
#include "cloth_anchor.h"
#include "cloth_bend.h"
#include "cloth_bend_connection.h"
#include "cloth_bones.h"
#include "cloth_capsule.h"
#include "cloth_cull.h"
#include "cloth_connection.h"
#include "cloth_matrices.h"
#include "cloth_skin.h"
#include "cloth_sphere.h"
#include "cloth_tether.h"
#include "cloth_verlet.h"

#define L(t, f) (uint32_t)sizeof(t), (uint32_t)offsetof(t, f)
#define S(t) (uint32_t)sizeof(t), 0u

extern "C" const uint32_t cloth_layout[] = {
    L(ClothBendPass, why),         L(ClothConnectionPass, end),          L(ClothBendConnectionPass, end),
    L(ClothTetherCall, fpsr),      L(ClothTetherResult, last),     L(ClothAnchorCall, range),
    L(ClothAnchorResult, why),     L(ClothAabbArgs, fpsr_in),      L(ClothAabbResult, last_pos),
    L(ClothCullArgs, fz),          L(ClothCullResult, inside_all), L(ClothVerletArgs, last),
    S(ClothVerletLast),            L(ClothMatricesArgs, left),     L(ClothCapsule, fz),
    L(ClothCapBatches, contacts),  L(ClothCapSingles, contacts),   L(ClothSphereArgs, spin),
    L(ClothSphereResult, why),     L(ClothSkinParams, fpsr_in),    L(ClothSkinBlock, stride),
    S(ClothSkinLast),              L(ClothBonesArgs, last),
};
