#[test]
fn native_helper_availability_matches_build_target() {
    assert_eq!(
        felan_voice_media::native_helper_available(),
        cfg!(target_os = "macos")
    );
}
