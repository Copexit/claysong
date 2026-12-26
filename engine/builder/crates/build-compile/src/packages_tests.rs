//! The VMA the build takes is new enough for the renderer: what gpu/vk/vk_vma.cpp calls of VMA 3.1 is what
//! [`VK_HEADERS`]' VMA needs (tests/test_target_reuse_memory.py checks the renderer's side).

use super::*;

#[test]
fn the_vma_taken_declares_what_the_renderer_calls() {
    let vma =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../gpu/vk/vk_vma.cpp")).unwrap();
    let package = VK_HEADERS.iter().find(|p| p.label == "VMA").unwrap();
    if vma.contains("vmaGetAllocationInfo2(") {
        assert_eq!(package.needs, Some("vmaGetAllocationInfo2"), "a VMA 3.0 would fail the renderer's build");
    }
}

#[test]
fn streamline_s_sdk_is_taken_for_a_windows_build_with_its_headers_only() {
    let d = crate::testdir("sl-sdk");
    let tree = Path::new("tree/third_party/streamline");
    let mut s = Settings::from_lookup(|_| None);
    s.sl_sdk = Some(d.clone());
    s.windows = true;
    let (none, why) = sl_sdk(&s, tree, true);
    assert!(none.is_none() && why.unwrap().contains("has no include/sl.h"), "a wrong CLAYSONG_SL_SDK: not the tree's");
    std::fs::create_dir_all(d.join("include")).unwrap();
    std::fs::write(d.join("include/sl.h"), "").unwrap();
    assert_eq!(sl_sdk(&s, tree, true), (Some(d.clone()), None), "a developer's own CLAYSONG_SL_SDK comes first");
    s.windows = false;
    let (none, why) = sl_sdk(&s, tree, true);
    assert!(none.is_none() && why.unwrap().contains("Windows game only"), "Streamline has no Linux runtime");
}

#[test]
fn a_windows_build_with_dlss_takes_streamline_s_headers_from_the_tree() {
    // (third_party/streamline: Streamline's MIT headers, compiled in as XeSS's are, with no reason to say why not)
    let tree = Path::new("tree/third_party/streamline");
    let mut s = Settings::from_lookup(|_| None);
    s.windows = true;
    assert_eq!(sl_sdk(&s, tree, true), (Some(tree.to_path_buf()), None));
    assert_eq!(sl_sdk(&s, tree, false), (None, None), "no DLSS: the layer serves DLSS FG only");
    s.windows = false;
    assert_eq!(sl_sdk(&s, tree, true), (None, None), "Linux: Streamline has no Linux runtime");
}
