//! Fixed opt-in executable fixtures. This module never invokes a coding provider.
use crate::core::execution::{FixtureResult, FixtureScenario};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

pub(crate) fn run(args: &[String]) -> anyhow::Result<()> {
    if args
        .first()
        .is_some_and(|arg| arg == "--fixture-descendant")
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        return runtime.block_on(async {
            let _ignore =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            std::fs::write("fixture-descendant.pid.tmp", std::process::id().to_string())?;
            std::fs::rename("fixture-descendant.pid.tmp", "fixture-descendant.pid")?;
            loop {
                println!("fixture descendant alive");
                std::io::stdout().flush()?;
                std::thread::sleep(Duration::from_millis(80));
            }
        });
    }
    anyhow::ensure!(
        args.len() == 5 && args[0] == "--fixture-child",
        "invalid private fixture invocation"
    );
    let scenario = FixtureScenario::ALL
        .into_iter()
        .find(|scenario| scenario.name() == args[1])
        .ok_or_else(|| anyhow::anyhow!("unknown fixture scenario"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut terminate = if matches!(
            scenario,
            FixtureScenario::IgnoreTerm
                | FixtureScenario::Child
                | FixtureScenario::LeaderExits
                | FixtureScenario::LateOutput
        ) {
            Some(tokio::signal::unix::signal(
                tokio::signal::unix::SignalKind::terminate(),
            )?)
        } else {
            None
        };
        std::fs::write(
            "fixture-output.txt",
            b"fixture subprocess wrote this file\n",
        )?;
        println!("FIXTURE process started; stdout evidence");
        eprintln!("FIXTURE stderr evidence");
        std::io::stdout().flush()?;
        if scenario == FixtureScenario::StdinStall {
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let mut prompt = Vec::new();
        std::io::stdin()
            .take(64 * 1024 + 1)
            .read_to_end(&mut prompt)?;
        anyhow::ensure!(prompt.len() <= 64 * 1024, "fixture prompt exceeded bound");
        std::fs::write("fixture-prompt.json", &prompt)?;
        if matches!(
            scenario,
            FixtureScenario::Child | FixtureScenario::LeaderExits
        ) {
            let mut child = Command::new(std::env::current_exe()?)
                .arg("--fixture-descendant")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            if scenario == FixtureScenario::LeaderExits {
                return Ok(());
            }
            let status = child.wait()?;
            anyhow::bail!("fixture descendant stopped: {status}");
        }
        if scenario == FixtureScenario::Flood {
            let bytes = [b'x'; 8192];
            loop {
                std::io::stdout().write_all(&bytes)?;
                std::io::stderr().write_all(&bytes)?;
            }
        }
        let duration = if matches!(
            scenario,
            FixtureScenario::Slow | FixtureScenario::IgnoreTerm | FixtureScenario::LateOutput
        ) {
            300
        } else {
            4
        };
        for tick in 0..duration {
            println!("fixture progress {tick}");
            eprintln!("fixture diagnostic {tick}");
            std::io::stdout().flush()?;
            if scenario==FixtureScenario::LateOutput {
                let signal=terminate.as_mut().ok_or_else(||anyhow::anyhow!("late-output fixture signal missing"))?;
                tokio::select! {
                    _=signal.recv()=>{println!("fixture late output and success after cancellation signal");break;},
                    _=tokio::time::sleep(Duration::from_millis(50))=>{}
                }
            }else{tokio::time::sleep(Duration::from_millis(50)).await;}

        }
        match scenario {
            FixtureScenario::Missing => {}
            FixtureScenario::Malformed => std::fs::write(&args[4], b"not JSON")?,
            FixtureScenario::Oversized => std::fs::write(&args[4], vec![b'x'; 65537])?,
            _ => {
                let result = FixtureResult {
                    fixture: true,
                    execution_id: args[2].clone(),
                    launch_token: args[3].clone(),
                    summary: "fixture file write and stdin round-trip succeeded".into(),
                    verification_passed: true,
                };
                let bytes = serde_json::to_vec(&result)?;
                std::fs::write(&args[4], bytes)?;
            }
        }
        anyhow::ensure!(
            scenario != FixtureScenario::Nonzero,
            "fixture nonzero exit with plausible result"
        );
        Ok(())
    })
}
