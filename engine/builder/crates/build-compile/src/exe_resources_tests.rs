//! The game's executable: its name on each OS, and the Windows game's resources (`exe_resources`, which its linking
//! takes): the manifest is always among them, as `claysong_manifest.res` in the build's folder with
//! `res::manifest_res()`'s bytes, beside the icon when the tree has one (tests/test_utf8_paths.py checks the manifest
//! itself).

use super::*;

fn options(name: &str) -> Options {
    let d = crate::testdir(name);
    for sub in ["root", "work", "gen", "build"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
    }
    Options {
        root: d.join("root"),
        work: d.join("work"),
        gen_dir: d.join("gen"),
        build_dir: d.join("build"),
        mode: Mode::Game,
        jobs: Some(1),
        store: None,
        settings: Settings::from_lookup(|_| None),
        ir_text: None,
        early: None,
        gate: None,
        carried_rust: None,
    }
}

#[test]
fn the_windows_game_links_the_manifest_with_or_without_an_icon() {
    let o = options("exe-resources");
    let l = Layout::of(&o);
    let manifest = l.out.join("claysong_manifest.res");
    assert_eq!(exe_resources(&o, &l).unwrap(), vec![manifest.clone()], "no icon in the tree: the manifest alone");
    assert_eq!(std::fs::read(&manifest).unwrap(), generated::res::manifest_res());

    // (an icon: Claysong's brand first, the manifest still last)
    let png = b"\x89PNG\r\n\x1a\nxyz";
    let mut ico = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
    ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(png);
    std::fs::create_dir_all(o.root.join("assets")).unwrap();
    std::fs::write(o.root.join("assets/claysong.ico"), &ico).unwrap();
    assert_eq!(exe_resources(&o, &l).unwrap(), vec![o.work.join("claysong_brand.res"), manifest]);
    let _ = std::fs::remove_dir_all(o.root.parent().unwrap());
}

#[test]
fn the_desktop_and_window_icons_use_separate_resource_groups() {
    let o = options("separate-exe-icons");
    let l = Layout::of(&o);
    let assets = o.root.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    let shell = b"\x89PNG\r\n\x1a\nshell".to_vec();
    let window = b"\x89PNG\r\n\x1a\nwindow".to_vec();
    std::fs::write(assets.join("claysong-desktop.ico"), build_core::res::ico_of(&[(32, shell.clone())])).unwrap();
    std::fs::write(assets.join("claysong-window.ico"), build_core::res::ico_of(&[(16, window.clone())])).unwrap();
    let files = exe_resources(&o, &l).unwrap();
    let data = std::fs::read(&files[0]).unwrap();
    let mut entries = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let size = u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let header = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap()) as usize;
        let kind = u16::from_le_bytes(data[at + 10..at + 12].try_into().unwrap());
        let id = u16::from_le_bytes(data[at + 14..at + 16].try_into().unwrap());
        entries.push((kind, id, &data[at + header..at + header + size]));
        at += header + size.next_multiple_of(4);
    }
    assert_eq!(entries[1], (3, 1, shell.as_slice()));
    assert_eq!((entries[2].0, entries[2].1, &entries[2].2[18..20]), (14, 1, [1, 0].as_slice()));
    assert_eq!(entries[3], (3, 2, window.as_slice()));
    assert_eq!((entries[4].0, entries[4].1, &entries[4].2[18..20]), (14, 2, [2, 0].as_slice()));
    let _ = std::fs::remove_dir_all(o.root.parent().unwrap());
}

#[test]
fn the_linux_game_is_named_claysong() {
    // (NVIDIA's Linux driver files its shader cache by the program's file name alone: tests/test_driver_cache_folder.py)
    assert_eq!(game_exe_name(true), "longshot-game");
    assert_eq!(game_exe_name(false), "longshot-game.exe");
}
