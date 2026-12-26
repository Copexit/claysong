//! The prompts' files changed where the game keeps them (was `tests/test_prompts_live.py` over `host/prompts.c`'s
//! `put_runs` and `hos_prompts_pool_gone`), in the stand-in host's guest memory.

use std::sync::Arc;

use host_sys::fake;

use super::*;

const N: usize = 4096;
const AT: u64 = 0x10_2000;

/// The game's file (4096 bytes of i * 7) and a base of all of it.
fn game() -> (Vec<u8>, Arc<Base>) {
    let game: Vec<u8> = (0..N).map(|i| (i * 7) as u8).collect();
    let mut b = b"HPBS".to_vec();
    b.extend(1u32.to_le_bytes());
    b.extend((N as u64).to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend(1u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend((N as u32).to_le_bytes());
    b.extend(&game);
    (game, Arc::new(Base::parse(b).expect("a base")))
}

fn run(off: u32, idx: u32, data: &[u8]) -> Run<'_> {
    Run { off, idx, data }
}

#[test]
fn a_change_puts_the_game_s_bytes_back_and_writes_its_runs_in_order() {
    fake::reset();
    fake::map(0x10_1000, 0x10000);
    let (game, src) = game();
    let mut window = game.clone();
    window[100..116].fill(0xAA);
    fake::write(AT, &window);
    let mut l = Region { src: Some(src), base: AT, lo: AT, hi: AT + N as u64, ..Region::default() };
    let aa = [0xAA; 16];
    l.keep_ranges(&[run(100, 0, &aa)]);
    // (the change: 0xBB at 200 (8), then 0xCC at 204 (8) over its end, and a run past the file's range)
    let (bb, cc) = ([0xBB; 8], [0xCC; 8]);
    let put = l.put_runs(&[run(200, 0, &bb), run(204, 1, &cc), run(N as u32 + 10, 2, &bb)]);
    assert_eq!(put, Put { written: 2, put_back: 1, outside: 1 });
    let now = fake::read(AT, N + 32);
    assert_eq!(&now[100..116], &game[100..116], "the game's own bytes back");
    assert_eq!(&now[200..204], &bb[..4]);
    assert_eq!(&now[204..212], &cc, "the later run over the earlier");
    assert_eq!(&now[..100], &game[..100]);
    assert_eq!(&now[212..N], &game[212..]);
    assert_eq!(now[N + 10], 0, "past the range: not written");
    assert_eq!(fake::marks(), vec![(AT + 100, 16), (AT + 200, 8), (AT + 204, 8)], "each write marked");
    assert_eq!(l.ranges, vec![(200, 8), (204, 8)], "the one not written: not kept");

    // (guarded: the game made a pointer at 300; a run over it is left alone, one beside it written)
    l.guarded = true;
    fake::write(AT + 300, &[0x7f; 8]);
    let put = l.put_runs(&[run(296, 0, &bb), run(400, 1, &cc)]);
    assert_eq!(put, Put { written: 1, put_back: 2, outside: 1 });
    let now = fake::read(AT, N);
    assert_eq!(&now[200..212], &game[200..212], "the change before: the game's bytes back");
    assert_eq!((now[296], now[300]), (game[296], 0x7f));
    assert_eq!(&now[400..408], &cc);
    assert_eq!(l.ranges, vec![(400, 8)]);

    // (the next change puts back only what was written: the game's pointer stays)
    let put = l.put_runs(&[run(N as u32 + 10, 0, &bb)]);
    assert_eq!((put.outside, put.put_back), (1, 1));
    let now = fake::read(AT, N);
    assert_eq!(now[300], 0x7f);
    assert_eq!(&now[400..408], &game[400..408]);

    // (the memory let go (base 0): nothing written, not even at a run's offset from 0)
    let before = fake::read(0x10_1000, 0x10000);
    l.base = 0;
    let put = l.put_runs(&[run(0x10_1000, 0, &bb)]);
    assert_eq!(put, Put::default());
    assert_eq!(fake::read(0x10_1000, 0x10000), before);
}

/// A texture file: "BNTX", its BRTD block's offset at +0x30, the block ("BRTD", size at +8) and its data.
fn textures() -> (Vec<u8>, Arc<Base>, [u64; 3]) {
    let mut f: Vec<u8> = (0..0x3000u32).map(|i| ((i * 13) >> 3) as u8).collect();
    f[..4].copy_from_slice(b"BNTX");
    f[0x30..0x38].copy_from_slice(&0x100u64.to_le_bytes());
    f[0x100..0x104].copy_from_slice(b"BRTD");
    f[0x108..0x110].copy_from_slice(&(0x3000u64 - 0x100).to_le_bytes());
    let samples = [0x800u64, 0x1400, 0x2800];
    let mut b = b"HPBS".to_vec();
    b.extend(1u32.to_le_bytes());
    b.extend((f.len() as u64).to_le_bytes());
    b.extend(3u32.to_le_bytes());
    for s in samples {
        b.extend(s.to_le_bytes());
    }
    b.extend(1u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend((f.len() as u32).to_le_bytes());
    b.extend(&f);
    (f.clone(), Arc::new(Base::parse(b).expect("a base")), samples)
}

#[test]
fn the_textures_pool_is_known_by_its_samples_and_let_go_at_its_finalize() {
    fake::reset();
    let (file, base, _) = textures();
    let mut t = Textures::default();
    let dd = [0xDD; 16];
    assert!(t.start(base, &[run(0x200, 0, &dd)]));
    assert_eq!((t.data_off, t.data_len), (0x110, 0x3000 - 0x110));
    // (the pool holds the texture data alone, from data_off; another pool does not hold the samples)
    let pool = 0x20_0000;
    fake::map(pool - 0x1000, 0x8000);
    fake::write(pool, &file[0x110..]);
    fake::map(0x40_0000, 0x4000);
    assert_eq!(t.pool(0x40_0000, 0x4000), Pool::No, "a pool without the samples");
    assert_eq!(t.pool(pool, 0x10), Pool::No, "a pool too small for a sample");
    assert_eq!(t.pool(pool, (0x3000 - 0x110) as u64), Pool::Found);
    assert_eq!(t.region.base, pool - 0x110);
    assert_eq!(t.region.ranges, vec![(0x200, 16)], "the runs served: put back at the first change");
    assert_eq!(t.pool(pool, (0x3000 - 0x110) as u64), Pool::No, "found once");
    // (a change: the served run's bytes back, the new run written)
    let ee = [0xEE; 8];
    let put = t.region.put_runs(&[run(0x300, 0, &ee)]);
    assert_eq!(put, Put { written: 1, put_back: 1, outside: 0 });
    assert_eq!(fake::read(pool - 0x110 + 0x300, 8), ee);
    assert_eq!(fake::read(pool - 0x110 + 0x200, 16), &file[0x200..0x210]);
    // (another pool's finalize leaves it be; its own lets it go, and nothing is written after)
    assert!(!t.pool_gone(0x40_0000));
    assert_eq!(t.region.base, pool - 0x110);
    assert!(t.pool_gone(pool));
    assert_eq!(t.region.base, 0);
    let before = fake::read(pool, 0x1000);
    assert_eq!(t.region.put_runs(&[run(0x300, 0, &dd)]), Put::default());
    assert_eq!(fake::read(pool, 0x1000), before);
    // (made again: found again, holding the file as served)
    assert_eq!(t.pool(pool, (0x3000 - 0x110) as u64), Pool::Found);
    assert_eq!(t.region.ranges, vec![(0x200, 16)]);
}

#[test]
fn a_file_that_is_no_texture_file_or_a_run_over_a_sample_is_not_looked_for() {
    let (mut file, base, samples) = textures();
    let mut t = Textures::default();
    let over = [0u8; 4];
    assert!(!t.start(base, &[run(samples[1] as u32 + 2, 0, &over)]), "a run over a sample");
    assert_eq!(t.pool(0x10_0000, 0x10000), Pool::No);
    file[..4].copy_from_slice(b"XXXX");
    let mut b = b"HPBS".to_vec();
    b.extend(1u32.to_le_bytes());
    b.extend((file.len() as u64).to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend(1u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend((file.len() as u32).to_le_bytes());
    b.extend(&file);
    assert!(!Textures::default().start(Arc::new(Base::parse(b).unwrap()), &[]), "no BNTX");
}

#[test]
fn the_host_s_memory_pool_hle_tells_the_mod() {
    let nvn =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../host/nvn_native.c"))
            .expect("host/nvn_native.c");
    let at = |marker: &str| nvn.find(marker).unwrap_or_else(|| panic!("{marker}"));
    let (init, fin) = (at("NV(nvnMemoryPoolInitialize"), at("NV(nvnMemoryPoolFinalize)"));
    let made = at("game_prompts_pool(o->mem, o->size);");
    let gone = at("game_prompts_pool_gone(o->mem);");
    assert!(init < made && made < fin, "nvnMemoryPoolInitialize tells the mod of the pool");
    assert!(fin < gone, "nvnMemoryPoolFinalize tells the mod a pool is gone");
}
