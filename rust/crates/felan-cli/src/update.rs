use crate::cli::Invocation;

pub(crate) struct Options {
    check: bool,
    json: bool,
}

pub(crate) fn parse(args: &[String]) -> Result<Invocation, String> {
    let mut options = Options {
        check: false,
        json: false,
    };
    for arg in args {
        match arg.as_str() {
            "--check" if !options.check => options.check = true,
            "--json" if !options.json => options.json = true,
            _ => return Err(usage()),
        }
    }
    if options.json && !options.check {
        return Err(usage());
    }
    Ok(Invocation::Update(options))
}

fn usage() -> String {
    "Usage: felan update [--check [--json]]".into()
}

pub(crate) fn run(options: Options) -> Result<u8, String> {
    if options.check {
        let message = "Update checks are not available in this build.";
        if options.json {
            println!(
                "{}",
                felan_json::to_string(&serde_json::json!({"error": message}))
            );
            return Ok(1);
        }
        return Err(message.into());
    }
    let source = crate::cli::absolute(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../apps/felan"
    )))?;
    if source.join("package.json").is_file() {
        return Err(format!(
            "Felan Code is running from a linked installation at {}. Update and rebuild that checkout, or unlink it before reinstalling with your package manager.",
            source.display()
        ));
    }
    Err("Update this Felan binary with the package manager that installed it.".into())
}
