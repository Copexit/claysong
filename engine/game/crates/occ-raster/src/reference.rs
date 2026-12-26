//! The tests' reference: the game's loop as its AArch64 code does it, pixel by pixel (main's test model, from the
//! disassembly instruction for instruction): the corners one at a time in the routine's order, each pixel's tile found
//! by a division, an interior tile written whole with the call's full-tile mask (x12) and counted once.

// (the game's compares, NaN and all: `!(a < b)` is not `a >= b`)
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use crate::kernel::{Args, MIP, MIP_DESC, Out, TILE, arm_fmaxnm, arm_fminnm, clamp_screen};

/// A tile touched (as [`crate::kernel`]'s, kept apart so the reference shares no code with what it checks).
fn touch(a: &Args, tx: i32, ty: i32, mask: u16, flag: u8, depth: f32) {
    let o = (ty as usize * a.tile_w as usize + tx as usize) * TILE;
    a.tiles.set_u16(o + 4, a.tiles.u16(o + 4) | mask);
    a.tiles.set_u8(o + 7, a.tiles.u8(o + 7) | flag);
    if a.tiles.f32(o) < depth {
        a.tiles.set_f32(o, depth);
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn run(a: &Args, full_mask: u32) -> Out {
    let mut pixel_count = 0u32;
    let td = i32::from(a.tile_dim);

    for iy in 0..a.grid_h {
        for ix in 0..a.grid_w {
            let idx = iy as usize * a.grid_w as usize + ix as usize;
            let h = a.heights.f32(idx * 4);
            let raw_flag = a.cell_flags.u8(idx);
            let xo = if (ix as u32) < a.x_cnt { ix as usize * 48 } else { 0 };
            let zo = if (iy as u32) < a.z_cnt { iy as usize * 48 } else { 0 };
            let xb: [f32; 4] = core::array::from_fn(|i| a.x_bounds.f32(xo + 4 * i));
            let zb: [f32; 4] = core::array::from_fn(|i| a.z_bounds.f32(zo + 4 * i));
            let h2 = a.height_step + h;

            let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, -f32::MAX, f32::MAX, -f32::MAX);
            let (mut min_z, mut max_z) = (f32::MAX, -f32::MAX);
            for k in 0..2 {
                let th = if k == 0 { h } else { h2 };
                let ty = a.y_range.mul_add(th, a.y_min);
                let xs = [(xb[2] - xb[0]).mul_add(th, xb[0]), (xb[3] - xb[1]).mul_add(th, xb[1])];
                let zs = [(zb[2] - zb[0]).mul_add(th, zb[0]), (zb[3] - zb[1]).mul_add(th, zb[1])];
                let wy = (-a.vw[2]).mul_add(ty, a.vw[3]);
                let xy = (-a.vx[2]).mul_add(ty, a.vx[3]);
                let yy = (-a.vy[2]).mul_add(ty, a.vy[3]);
                let zy = (-a.vz[2]).mul_add(ty, a.vz[3]);
                for (cx, &x) in xs.iter().enumerate() {
                    let wxy = a.vw[0].mul_add(x, wy);
                    let xxy = a.vx[0].mul_add(x, xy);
                    let yxy = a.vy[0].mul_add(x, yy);
                    let zxy = a.vz[0].mul_add(x, zy);
                    for (cz, &z) in zs.iter().enumerate() {
                        let inv_w = 1.0 / a.vw[1].mul_add(z, wxy);
                        let nx = a.vx[1].mul_add(z, xxy) * inv_w;
                        let ny = a.vy[1].mul_add(z, yxy) * inv_w;
                        let nz = (-a.vz[1]).mul_add(z, -zxy);
                        if !(h >= 1.0) || !(k == 0 && cx == 0 && cz == 0) {
                            if min_x > nx {
                                min_x = nx;
                            }
                            if max_x < nx {
                                max_x = nx;
                            }
                            if min_y > ny {
                                min_y = ny;
                            }
                            if max_y < ny {
                                max_y = ny;
                            }
                            if !(h >= 1.0) {
                                if min_z > nz {
                                    min_z = nz;
                                }
                                if max_z < nz {
                                    max_z = nz;
                                }
                            }
                        } else {
                            min_x = arm_fminnm(nx, f32::MAX);
                            max_x = arm_fmaxnm(nx, -f32::MAX);
                            min_y = arm_fminnm(ny, f32::MAX);
                            max_y = arm_fmaxnm(ny, -f32::MAX);
                        }
                    }
                }
            }
            if h >= 1.0 {
                min_z = arm_fminnm(a.far_depth, f32::MAX);
                max_z = arm_fmaxnm(a.far_depth, -f32::MAX);
            }
            if min_z < a.cull_min_z {
                continue;
            }
            let flag_hi = if min_z > a.flag_depth_thresh { 0 } else { a.flag_hi_bit };
            let cell_flag = (flag_hi | (u32::from(raw_flag) & a.flag_mask)) as u8;
            let cell_depth = if a.clamp_depth_min > max_z { a.clamp_depth_min } else { max_z };

            let x0 = clamp_screen(((min_x + 1.0) * 0.5).mul_add(a.sw, a.bias), a.sw_m1);
            let x1 = clamp_screen(((max_x + 1.0) * 0.5).mul_add(a.sw, -a.bias), a.sw_m1);
            let y0 = a.screen_h - 1 - clamp_screen(((max_y + 1.0) * 0.5).mul_add(a.sh, -a.bias), a.sh_m1);
            let y1 = a.screen_h - 1 - clamp_screen(((min_y + 1.0) * 0.5).mul_add(a.sh, a.bias), a.sh_m1);
            if x0 > x1 || y0 > y1 {
                continue;
            }

            let (mut tx_lo, mut tx_hi, mut ty_lo, mut ty_hi, mut has_int) = (0, 0, 0, 0, false);
            if a.use_interior_fastpath {
                tx_lo = (x0 + td - 1) / td;
                tx_hi = (x1 + 1) / td;
                ty_lo = (y0 + td - 1) / td;
                ty_hi = (y1 + 1) / td;
                has_int = ty_lo < ty_hi && tx_lo < tx_hi;
                if has_int {
                    for ty in ty_lo..ty_hi {
                        for tx in tx_lo..tx_hi {
                            touch(a, tx, ty, full_mask as u16, cell_flag, cell_depth);
                            pixel_count = pixel_count.wrapping_add(1);
                        }
                    }
                }
            }
            for py in y0..=y1 {
                let ty = py / td;
                let ly = py - ty * td;
                for px in x0..=x1 {
                    let tx = px / td;
                    if has_int && ty >= ty_lo && ty < ty_hi && tx >= tx_lo && tx < tx_hi {
                        continue;
                    }
                    let lx = px - tx * td;
                    touch(a, tx, ty, (1u32 << (ly * td + lx)) as u16, cell_flag, cell_depth);
                    pixel_count = pixel_count.wrapping_add(1);
                }
            }
        }
    }

    let not_full = !0u32 << (td * td);
    let far_thresh = a.far_depth * 0.999_f32;
    let (mut far_cnt, mut unfilled, mut unflagged) = (0u32, 0u32, 0u32);
    let (mut g_min, mut g_max, mut g_flags) = (-1.0f32, -1.0f32, 0u8);
    let t = a.tiles;
    for ty in 0..a.tile_h {
        for tx in 0..a.tile_w {
            let o = (ty as usize * a.tile_w as usize + tx as usize) * TILE;
            let d;
            if (u32::from(t.u16(o + 4)) ^ not_full) != 0xffff_ffff {
                t.set_u8(o + 6, t.u8(o + 6) | 2);
                d = a.far_depth;
                t.set_f32(o, d);
                unfilled += 1;
            } else {
                d = t.f32(o);
                if far_thresh <= d {
                    t.set_u8(o + 6, t.u8(o + 6) | 1);
                    far_cnt += 1;
                }
                if t.u8(o + 7) & 3 == 0 {
                    unflagged += 1;
                }
            }
            let tf = t.u8(o + 7);
            let gv = g_min >= 0.0 && g_max >= 0.0;
            if !gv || !(g_min < d) {
                g_min = d;
            }
            if !gv || !(g_max > d) {
                g_max = d;
            }
            g_flags |= tf;
            if a.n_mips != 0 {
                let (descs, m) = (a.mip_descs.unwrap(), a.mips.unwrap());
                let mut mi = (ty >> 1) as u32 * u32::from(descs.u16(0)) + (tx >> 1) as u32;
                if mi >= a.mip_cap {
                    mi = 0;
                }
                let mo = mi as usize * MIP;
                let mv = m.f32(mo) >= 0.0 && m.f32(mo + 4) >= 0.0;
                if !mv || !(m.f32(mo) < d) {
                    m.set_f32(mo, d);
                }
                if !mv || !(m.f32(mo + 4) > d) {
                    m.set_f32(mo + 4, d);
                }
                m.set_u8(mo + 8, m.u8(mo + 8) | tf);
            }
        }
    }
    let inv_total = 1.0f32 / (a.tile_w * a.tile_h) as f32;
    let mut out = Out {
        pixel_count,
        stats: [far_cnt as f32 * inv_total, unfilled as f32 * inv_total, inv_total * 0.0, unflagged as f32 * inv_total],
        global_min: g_min,
        global_max: g_max,
        global_flags: g_flags,
        max_mip_out: 0,
    };

    if a.n_mips >= 2 {
        let (descs, m) = (a.mip_descs.unwrap(), a.mips.unwrap());
        let desc = |i: u32| {
            let o = i as usize * MIP_DESC;
            (u32::from(descs.u16(o)), u32::from(descs.u16(o + 2)), u32::from(descs.u16(o + 4)))
        };
        for k in 0..u32::from(a.n_mips) - 1 {
            let (sw, sh, so) = desc(if k < a.mip_desc_cnt { k } else { 0 });
            let (dw, _, dof) = desc(if k + 1 < a.mip_desc_cnt { k + 1 } else { 0 });
            if sh == 0 || sw == 0 {
                continue;
            }
            for sy in 0..sh {
                for sx in 0..sw {
                    let mut doff = dof + (sy >> 1) * dw + (sx >> 1);
                    if doff >= a.mip_cap {
                        doff = 0;
                    }
                    let mut soff = so + sy * sw + sx;
                    if soff >= a.mip_cap {
                        soff = 0;
                    }
                    let (dm, sm) = (doff as usize * MIP, soff as usize * MIP);
                    if (sy | sx) & 1 == 0 {
                        m.set_f32(dm, -1.0);
                        m.set_f32(dm + 4, -1.0);
                        m.set_u8(dm + 8, 0);
                    }
                    if !(m.f32(sm) >= 0.0 && m.f32(sm + 4) >= 0.0) {
                        continue;
                    }
                    let dv = m.f32(dm) >= 0.0 && m.f32(dm + 4) >= 0.0;
                    if !dv || !(m.f32(dm) < m.f32(sm)) {
                        m.set_f32(dm, m.f32(sm));
                    }
                    if !dv || !(m.f32(dm + 4) > m.f32(sm + 4)) {
                        m.set_f32(dm + 4, m.f32(sm + 4));
                    }
                    m.set_u8(dm + 8, m.u8(dm + 8) | m.u8(sm + 8));
                }
            }
        }
    }
    out.max_mip_out = a.max_mip_cfg.min(a.n_mips).wrapping_sub(1);
    out
}
