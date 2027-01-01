use super::*;
use std::io::Write;

#[derive(Debug, PartialEq)]
pub(crate) enum Options {
    Off,
    Listen {
        project: PathBuf,
        delay: Duration,
        duration: Duration,
        turns: Option<u32>,
    },
}

pub(in crate::memory) fn parse(args: Vec<OsString>) -> Result<MemoryCommand, CliError> {
    if args.is_empty() || (args.len() == 1 && args[0] == "off") {
        return Ok(MemoryCommand::Watch(Options::Off));
    }
    let invalid = || usage_error("invalid watch authorization, see memory --help");
    let wake = match args[0].to_str() {
        Some("notice") => false,
        Some("wake") => true,
        _ => return Err(invalid()),
    };
    let mut flags = std::collections::BTreeMap::new();
    for pair in args[1..].chunks(2) {
        let [key, value] = pair else {
            return Err(invalid());
        };
        if flags
            .insert(
                key.to_str().ok_or_else(invalid)?,
                value.to_str().ok_or_else(invalid)?,
            )
            .is_some()
        {
            return Err(invalid());
        }
    }
    let project = PathBuf::from(flags.remove("--project").ok_or_else(invalid)?);
    let seconds = flags
        .remove("--seconds")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| (1..=3600).contains(n))
        .ok_or_else(invalid)?;
    let delay = flags
        .remove("--after-seconds")
        .unwrap_or("0")
        .parse::<u64>()
        .map_err(|_| invalid())?;
    let turns = if wake {
        if flags.remove("--coordinator") != Some("local-review")
            || flags.remove("--cost-micros") != Some("0")
        {
            return Err(invalid());
        }
        Some(
            flags
                .remove("--turns")
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| (1..=32).contains(n))
                .ok_or_else(invalid)?,
        )
    } else {
        None
    };
    if !flags.is_empty() || !project.is_absolute() || delay > 3600 {
        return Err(invalid());
    }
    Ok(MemoryCommand::Watch(Options::Listen {
        project,
        delay: Duration::from_secs(delay),
        duration: Duration::from_secs(seconds),
        turns,
    }))
}

fn emit(value: Value, as_json: bool) -> Result<(), CliError> {
    let mut output = std::io::stdout().lock();
    let line = if as_json {
        json!({"ok":true,"result":value})
    } else {
        value
    };
    writeln!(output, "{line}")
        .and_then(|_| output.flush())
        .map_err(|_| map_error(ReadError::Unavailable))
}

pub(in crate::memory) fn run(options: Options, as_json: bool) -> Result<ExitCode, CliError> {
    if options == Options::Off {
        emit(json!({"mode":"off","turns":0}), as_json)?;
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(target_os = "linux")]
    return local::listen(options, as_json);
    #[cfg(not(target_os = "linux"))]
    Err(map_error(ReadError::Unsupported))
}

#[cfg(target_os = "linux")]
mod local {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs::{File, OpenOptions};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::time::{Instant, SystemTime};

    fn directory(path: &Path) -> Result<File, CliError> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|_| map_error(ReadError::Unavailable))
    }

    fn verify(handle: &File, path: &Path) -> Result<(), CliError> {
        let id = |file: &File| {
            file.metadata()
                .map(|m| (m.dev(), m.ino()))
                .map_err(|_| map_error(ReadError::StaleRoot))
        };
        if id(handle)? != id(&directory(path)?)? {
            return Err(map_error(ReadError::StaleRoot));
        }
        Ok(())
    }

    pub(super) fn listen(options: Options, as_json: bool) -> Result<ExitCode, CliError> {
        let Options::Listen {
            project,
            delay,
            duration,
            turns,
        } = options
        else {
            unreachable!()
        };
        let start = Instant::now() + delay;
        let end = start + duration;
        let mut clock = SystemTime::now();
        let expires = clock + delay + duration;
        let validate = |control: &DiscoveryControl| {
            let root = resolve_local_memory_directory(
                &project,
                &control.read_control().map_err(map_error)?,
            )
            .map_err(map_error)?;
            if project != root || !root.to_str().is_some_and(path_policy::readable) {
                return Err(map_error(ReadError::Denied));
            }
            let scope =
                inspect_local_memory_scope(&root, &MarkerAccess { root: root.clone() }, control)
                    .map_err(map_error)?;
            if scope.scope.state != "ready"
                || !scope.scope.ancestry_complete
                || !scope.blocked_paths.is_empty()
                || resolved_root(&scope) != Some(&root)
            {
                return Err(map_error(ReadError::Denied));
            }
            Ok(())
        };
        validate(&DiscoveryControl::new(Duration::from_secs(5)))?;
        let root = directory(&project)?;
        let kit_path = project.join(".voktty");
        let kit = directory(&kit_path)?;
        if turns.is_some() {
            root.try_lock().map_err(|_| map_error(ReadError::Busy))?;
        }
        let check = || {
            verify(&root, &project)?;
            verify(&kit, &kit_path)
        };
        let access = QueryAccess {
            root: project.clone(),
            target: None,
            plans: None,
            archive: false,
        };
        let scope = voktty_memory_local::LocalMemoryStore::event_scope(&project, None)
            .map_err(|error| map_error(ReadError::Store(error)))?;
        let mode = if turns.is_some() { "wake" } else { "notice" };
        let mut seen = BTreeSet::new();
        let mut baseline = None;
        let mut count = 0;
        let mut live = || {
            let now = SystemTime::now();
            let valid = now >= clock && now < expires && Instant::now() < end;
            clock = now;
            valid
        };
        std::thread::sleep(start.saturating_duration_since(Instant::now()));
        'session: while live() {
            let control = DiscoveryControl::new(
                Duration::from_secs(12).min(end.saturating_duration_since(Instant::now())),
            );
            check()?;
            validate(&control)?;
            let (docs, config) =
                read_query_documents(&project, None, &access, &control).map_err(map_error)?;
            check()?;
            let initial = baseline.is_none();
            if baseline.get_or_insert_with(|| config.clone()) != &config {
                return Err(map_error(ReadError::StaleInstallation));
            }
            for (path, text) in &docs {
                if !path.starts_with(".voktty/continuity/handoffs/")
                    || !has_publication_tail(path, text)
                {
                    continue;
                }
                let revision = hex::encode(Sha256::digest(text));
                let id = hex::encode(Sha256::digest(
                    json!([scope, "handoff", path, revision]).to_string(),
                ));
                if !seen.insert(id.clone()) {
                    continue;
                }
                if seen.len() > 4096 {
                    return Err(map_error(ReadError::Limit));
                }
                if initial {
                    continue;
                }
                check()?;
                if !live() {
                    break 'session;
                }
                // This process owns the only worker. No queued dispatch can outlive its grant.
                let mut receipt = json!({"mode":mode,"event":id,"kind":"handoff","costMicros":0});
                if turns.is_some() {
                    count += 1;
                    let report = review::report(&docs, &config, 1, &project);
                    receipt["turn"] = json!(count);
                    receipt["findings"] = report["total"].clone();
                    receipt["incomplete"] = report["incomplete"].clone();
                }
                check()?;
                emit(receipt, as_json)?;
                if turns == Some(count) {
                    return Ok(ExitCode::SUCCESS);
                }
            }
            if !live() {
                break;
            }
            if initial {
                emit(
                    json!({"mode":mode,"ready":true,"turnLimit":turns,"costMicros":0}),
                    as_json,
                )?;
            }
            std::thread::sleep(
                Duration::from_secs(2).min(end.saturating_duration_since(Instant::now())),
            );
        }
        emit(json!({"mode":mode,"stopped":true,"turns":count}), as_json)?;
        Ok(ExitCode::SUCCESS)
    }
}
