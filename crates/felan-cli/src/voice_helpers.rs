use felan_voice_media::driver::HelperCommand;
use std::process::ExitCode;

pub const AUDIO_ENTRY_ARG: &str = "--internal-voice-helper";
pub const KEYS_ENTRY_ARG: &str = "--internal-voice-keys";
pub const UNAVAILABLE: &str =
    "This build has no voice helper; set FELAN_VOICE_HELPER to an external helper executable.";

pub fn command() -> Result<HelperCommand, String> {
    if !felan_voice_media::native_helper_available()
        && !std::env::var_os("FELAN_VOICE_HELPER").is_some_and(|value| !value.is_empty())
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(HelperCommand::new(
        std::env::current_exe().map_err(|error| error.to_string())?,
        vec![AUDIO_ENTRY_ARG.into()],
        vec![KEYS_ENTRY_ARG.into()],
    ))
}

pub fn entry(first: Option<&str>) -> Option<ExitCode> {
    if !felan_voice_media::native_helper_available()
        || !matches!(first, Some(AUDIO_ENTRY_ARG | KEYS_ENTRY_ARG))
    {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
            .and_then(|runtime| {
                runtime.block_on(async {
                    if first == Some(KEYS_ENTRY_ARG) {
                        felan_voice_media::run_keys(tokio::io::stdin(), tokio::io::stdout()).await
                    } else {
                        felan_voice_media::run_helper(tokio::io::stdin(), tokio::io::stdout()).await
                    }
                    .map_err(|error| error.to_string())
                })
            });
        if let Err(error) = result {
            eprintln!("{error}");
            return Some(ExitCode::FAILURE);
        }
        Some(ExitCode::SUCCESS)
    }
    #[cfg(not(target_os = "macos"))]
    None
}
