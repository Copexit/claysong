//! A second installation can reuse completed preparation only while its inputs and shader cache match.
use build_core::report::{Event, Format, Reporter};
use build_driver::{BuildOptions, CompileShaders, GameSource, build, folder, layout::Work, shaders};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn instance(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let mut record = folder::Record::new("builder", &GameSource::Nup(dir.join("example.nup")), &[]);
    record.stamp =
        Some(folder::Stamp { builder: "builder".into(), profile: "profile".into(), game: "game".into(), mods: None });
    record.write(dir).unwrap();
    fs::write(dir.join("claysong_version.txt"), "translator_stamp=abcd1234\n").unwrap();
    for name in shaders::key_files(cfg!(windows)) {
        fs::write(dir.join(name), name.as_bytes()).unwrap();
    }
}

#[test]
fn a_second_instance_reuses_only_matching_successful_shader_preparation() {
    if !cfg!(any(windows, target_os = "linux")) {
        return;
    }
    let flag = "CLAYSONG_TEST_SHARED_PREPARATION";
    let Some(root) = std::env::var_os(flag).map(std::path::PathBuf::from) else {
        let root = std::env::temp_dir().join(format!("claysong-instance-preparation-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_second_instance_reuses_only_matching_successful_shader_preparation", "--nocapture"])
            .env(flag, &root)
            .env("CLAYSONG_CACHE", root.join("cache"))
            .env("LONGSHOT_SHADER_STORE", root.join("store"))
            .env_remove("CLAYSONG_NO_PREPARE")
            .env_remove("HOS_SCENE_RGBA16F")
            .env_remove("HOS_ENV_FILE")
            .status()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(status.success());
        return;
    };
    let (first, second) = (root.join("first"), root.join("second"));
    instance(&first);
    instance(&second);
    let get = |k: &str| std::env::var(k).ok();
    let cache = shaders::shared_dir(&first, get).unwrap();
    assert_eq!(shaders::shared_dir(&second, get), Some(cache.clone()));
    fs::create_dir_all(&cache).unwrap();
    fs::create_dir_all(root.join("store")).unwrap();
    let header = |magic: &[u8; 4]| {
        let mut h = magic.to_vec();
        h.extend(2u32.to_le_bytes());
        h.extend(7u32.to_le_bytes());
        h.extend([0; 4]);
        h
    };
    let mut pack = header(b"LSPK");
    let mut index = header(b"LSPI");
    for id in [1u64, 2u64] {
        let offset = pack.len() as u64 + 24;
        for field in [id, id, 1 | 4 << 32] {
            pack.extend(field.to_le_bytes());
        }
        pack.extend(1u32.to_le_bytes());
        for field in [id, id, offset, 1 | 4 << 32] {
            index.extend(field.to_le_bytes());
        }
    }
    fs::write(root.join("store/spirv.zpack"), &pack).unwrap();
    fs::write(root.join("store/spirv.zidx"), &index).unwrap();
    let mut programs = [0u8; 17];
    programs[..4].copy_from_slice(b"HSP1");
    programs[4..8].copy_from_slice(&7u32.to_le_bytes());
    fs::write(cache.join("longshot_programs.bin"), programs).unwrap();
    fs::write(cache.join("longshot_prepared.bin"), [1; 48]).unwrap();
    fs::write(cache.join("longshot_vk_pipelines.bin"), b"pipelines").unwrap();
    let stale = |dir: &Path| shaders::would_prepare(dir, None, cfg!(windows), CompileShaders::Most, get);
    assert!(stale(&second));
    let driver = shaders::driver_id(get).unwrap();
    let old =
        shaders::Record::of(&first, cfg!(windows), CompileShaders::Most, &driver, false, &Default::default()).unwrap();
    old.write(&first);
    assert!(!stale(&first), "the original installation can still use its matching key");
    let reporter = build_core::report::Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
    assert!(shaders::prepare_unless_kept(
        &first.join("no executable"),
        &first,
        None,
        cfg!(windows),
        CompileShaders::Most,
        1,
        get,
        &reporter
    ));
    assert!(stale(&second), "an old key cannot certify the shared cache for another installation");
    shaders::remember(&first, None, cfg!(windows), CompileShaders::Most, get);
    assert!(
        !stale(&second),
        "a fresh folder with identical inputs and completed shared caches should skip preparation"
    );
    assert!(shaders::would_prepare(&second, None, cfg!(windows), CompileShaders::All, get));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let off = root.join("profile-off");
        let on = root.join("profile-on");
        fs::create_dir_all(off.join("settings")).unwrap();
        fs::create_dir_all(on.join("settings")).unwrap();
        fs::write(off.join("settings/settings.ini"), "hdr=2\nhdr_tone_mapper=0\n").unwrap();
        fs::write(on.join("settings/settings.ini"), "hdr=2\nhdr_tone_mapper=1\n").unwrap();
        let exe = root.join("prepare");
        fs::write(&exe, "#!/bin/sh\ncat \"$LONGSHOT_PROFILE/settings/settings.ini\" >> \"$LONGSHOT_SHADER_CACHE/seen\"\necho '@@done shaders'\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(shaders::prepare_unless_kept(&exe, &first, Some(&off), false, CompileShaders::All, 1, get, &reporter));
        assert!(shaders::would_prepare(&second, Some(&on), false, CompileShaders::All, get));
        assert!(shaders::prepare_unless_kept(&exe, &second, Some(&on), false, CompileShaders::All, 1, get, &reporter));
        assert_eq!(
            fs::read_to_string(cache.join("seen")).unwrap(),
            "hdr=2\nhdr_tone_mapper=0\nhdr=2\nhdr_tone_mapper=1\n"
        );
        assert!(!shaders::would_prepare(&second, Some(&on), false, CompileShaders::All, get));
    }
    let plan_reuses_shaders = || {
        let cached = Arc::new(AtomicBool::new(false));
        let observed = cached.clone();
        let report = Reporter::to(Format::Text, Box::new(std::io::sink())).observed(Some(Arc::new(move |event| {
            if let Event::BuildPlan { shaders_cached, .. } = event {
                observed.store(*shaders_cached, Ordering::Relaxed);
            }
        })));
        let mut options = BuildOptions::new(GameSource::Nup(root.join("example.nup")), &second);
        options.root = Some(root.clone());
        build::report_plan(&options, &Work::at(root.join("work")), 24, true, &report);
        cached.load(Ordering::Relaxed)
    };
    assert!(plan_reuses_shaders(), "the build plan should account for the matching cache");
    let renderer = second.join(shaders::key_files(cfg!(windows))[0]);
    fs::write(&renderer, b"a different renderer").unwrap();
    assert!(stale(&second));
    assert!(!plan_reuses_shaders(), "a renderer change should restore the cold shader budget");
    fs::copy(first.join(shaders::key_files(cfg!(windows))[0]), &renderer).unwrap();
    assert!(!stale(&second), "restoring a previously prepared renderer reuses its receipt");
    fs::write(root.join("store/spirv.zidx"), b"incomplete index").unwrap();
    assert!(stale(&first), "a folder-local record cannot override a missing SPIR-V generation");
    fs::write(root.join("store/spirv.zidx"), &index[..48]).unwrap();
    fs::write(root.join("store/spirv.zpack"), &pack[..44]).unwrap();
    assert!(stale(&first), "a valid, nonempty but truncated store needs preparation");
    fs::write(root.join("store/spirv.zidx"), &index).unwrap();
    fs::write(root.join("store/spirv.zpack"), &pack).unwrap();
    assert!(!stale(&first));
    // Play grows both caches: the first start saves the pipeline cache with what the preparation left to it (the mesh
    // fallback's compute pipelines), a later start writes the play files into it, and each program translated in play is
    // appended to the program cache. None of that is a reason to prepare again at the next Play.
    let grow = |name: &str, more: &[u8]| {
        let mut bytes = fs::read(cache.join(name)).unwrap();
        bytes.extend_from_slice(more);
        fs::write(cache.join(name), bytes).unwrap();
    };
    grow("longshot_vk_pipelines.bin", b" and the first start's own");
    assert!(!stale(&first), "the game's own save of a larger pipeline cache keeps the preparation");
    assert!(!stale(&second), "and keeps it for another installation sharing the cache");
    grow("longshot_programs.bin", b"a program translated in play");
    assert!(!stale(&first), "a program the game appended to the program cache keeps the preparation");
    assert!(!stale(&second));
    fs::write(cache.join("longshot_vk_pipelines.bin"), b"partial").unwrap();
    assert!(stale(&first), "a stale local record cannot bless a replaced pipeline cache");
    assert!(stale(&second));
    fs::remove_file(cache.join("longshot_vk_pipelines.bin")).unwrap();
    assert!(stale(&second));
}
