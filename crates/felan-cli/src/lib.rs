mod acp;
mod application;
mod build_identity;
mod cli;
mod config;
mod daemon;
mod headless;
mod savings;
mod suggestions;
mod update;
mod voice;
pub mod voice_helpers;
pub mod voice_launcher;

pub use application::{client_options, daemon_target, launch_command};
pub use cli::{AcpOptions, HeadlessOptions, Mode, TuiOptions};

pub const DAEMON_ENTRY_ARG: &str = "--internal-daemon";

pub async fn run_cli(args: &[String]) -> u8 {
    let result = if args
        .first()
        .is_some_and(|arg| arg == build_identity::ENTRY_ARG)
    {
        build_identity::print(args)
    } else {
        match cli::parse(args) {
            Ok(cli::Invocation::Print(line)) => {
                println!("{line}");
                Ok(0)
            }
            Ok(cli::Invocation::Headless(options)) => headless::run(options).await,
            Ok(cli::Invocation::Tui(options)) => run_tui(options).await,
            Ok(cli::Invocation::Acp(options)) => run_acp(options).await,
            Ok(cli::Invocation::Daemon(options)) => daemon::run(options).await,
            Ok(cli::Invocation::Savings(options)) => savings::run(options).await,
            Ok(cli::Invocation::Voice(options)) => voice::run(options).await,
            Ok(cli::Invocation::Update(options)) => update::run(options),
            Err(error) => Err(error),
        }
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

pub async fn run_tui(options: TuiOptions) -> Result<u8, String> {
    tui::run(options).await
}

mod tui;

pub async fn run_acp(options: AcpOptions) -> Result<u8, String> {
    acp::run(options).await
}

#[cfg(test)]
mod tests {
    use crate::cli::{Invocation, parse};
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Recorded {
        args: Vec<String>,
        exit: u8,
        stdout: Vec<String>,
        stderr: Vec<String>,
    }

    #[test]
    fn original_argument_cases() {
        let cases: Vec<Recorded> = serde_json::from_value(
            felan_json::parse(include_str!("../recordings/arguments.json")).unwrap(),
        )
        .unwrap();
        for case in cases {
            match parse(&case.args) {
                Ok(Invocation::Print(line)) => {
                    assert_eq!(case.exit, 0, "{:?}", case.args);
                    assert_eq!(case.stdout.join("\n"), line, "{:?}", case.args);
                    assert!(case.stderr.is_empty(), "{:?}", case.args);
                }
                Err(error) => {
                    assert_eq!(case.exit, 1, "{:?}", case.args);
                    assert_eq!(case.stderr.join("\n"), error, "{:?}", case.args);
                    assert!(case.stdout.is_empty(), "{:?}", case.args);
                }
                Ok(_) => panic!("expected a terminal argument outcome for {:?}", case.args),
            }
        }
    }
    #[test]
    fn original_launch_options() {
        use crate::Mode;
        use serde_json::json;

        let cases = felan_json::parse(include_str!("../recordings/launches.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let args = serde_json::from_value::<Vec<String>>(case["args"].clone()).unwrap();
            let (kind, mut options) = match parse(&args).unwrap() {
                Invocation::Acp(o) => (
                    if o.login { "login" } else { "acp" },
                    json!({"daemonRuntime": o.daemon_runtime}),
                ),
                Invocation::Tui(o) => (
                    "tui",
                    json!({"daemonRuntime": o.daemon_runtime, "continueRecent": o.continue_recent,
                    "verbose": o.verbose, "sessionId": o.session_id, "sessionDir": o.session_dir, "initialMessage": o.initial_message,
                    "config": o.config, "presentation": (o.presentation != json!({})).then_some(o.presentation),
                    "resume": o.resume.then_some(true), "restartArgs": (!o.restart_args.is_empty()).then_some(o.restart_args),
                    "extensionPaths": (!o.extension_paths.is_empty()).then_some(o.extension_paths)}),
                ),
                Invocation::Headless(o) => (
                    "headless",
                    json!({"daemonRuntime": o.daemon_runtime, "continueRecent": o.continue_recent,
                    "sessionId": o.session_id, "sessionDir": o.session_dir, "initialMessage": o.initial_message, "config": o.config,
                    "mode": if o.mode == Mode::Json { "json" } else { "text" }, "provider": o.provider, "model": o.model, "thinkingLevel": o.thinking}),
                ),
                _ => panic!("expected a launch for {args:?}"),
            };
            options
                .as_object_mut()
                .unwrap()
                .retain(|_, value| !value.is_null());
            let actual = json!({"kind": kind, "options": options, "exit": 0});
            assert_eq!(
                felan_json::parse(&felan_json::to_string(&actual)).unwrap(),
                json!({"kind": case["kind"], "options": case["options"], "exit": case["exit"]})
            );
        }
    }
}
