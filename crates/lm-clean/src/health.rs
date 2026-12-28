//! `lm clean health`: drives, btrfs, free space and services. It only reads.

use std::{collections::BTreeSet, fs};

use lm_core::{Ctx, Exit, Result, Size, anyhow, bail};
use serde::Serialize;
use serde_json::Value;

use crate::{decide::count, glob};

/// Drives that are not hardware.
const VIRTUAL: &[&str] = &["dm-", "fd", "loop", "md", "nbd", "ram", "sr", "zram"];
/// Counters of a SATA drive that stay at zero while it is healthy.
const BAD_SECTORS: &[u64] = &[5, 197, 198];
/// Free space is low under a tenth of the drive, unless that is still a lot.
const PLENTY: u64 = 50 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum State {
    Ok,
    Problem,
    NotChecked,
}

#[derive(Debug, Serialize)]
struct Check {
    area: &'static str,
    name: String,
    state: State,
    detail: String,
}

impl Check {
    fn new(
        area: &'static str,
        name: impl Into<String>,
        state: State,
        detail: impl Into<String>,
    ) -> Self {
        Self { area, name: name.into(), state, detail: detail.into() }
    }
}

pub fn run(ctx: &Ctx) -> Result<Exit> {
    let mut checks = drives(ctx)?;
    for (area, found) in [("btrfs", btrfs(ctx)), ("space", space(ctx)), ("services", services(ctx))] {
        match found {
            Ok(found) => checks.extend(found),
            Err(error) => checks.push(Check::new(area, area, State::NotChecked, format!("{error:#}"))),
        }
    }
    ctx.ui.json(&checks)?;
    let row = |check: &Check| {
        let state = match check.state {
            State::Ok => "ok",
            State::Problem => "PROBLEM",
            State::NotChecked => "not checked",
        };
        vec![state.into(), check.name.clone(), check.detail.clone()]
    };
    ctx.ui.table(&checks.iter().map(row).collect::<Vec<_>>());
    let bad = checks.iter().any(|check| check.state == State::Problem);
    Ok(if bad { Exit::Problems } else { Exit::Ok })
}

fn drives(ctx: &Ctx) -> Result<Vec<Check>> {
    let names: Vec<String> = glob::children(&ctx.paths.system("/sys/block"))
        .iter()
        .filter_map(|path| Some(path.file_name()?.to_str()?.to_owned()))
        .filter(|name| !VIRTUAL.iter().any(|start| name.starts_with(start)))
        .collect();
    if !ctx.have("smartctl") {
        let hint = "install smartmontools to check drives: sudo pacman -S smartmontools";
        return Ok(vec![Check::new("drives", "drives", State::NotChecked, hint)]);
    }
    let read = |root: bool, name: &str| -> Result<Value> {
        let args = ["--json", "--health", "--attributes", "--info", &format!("/dev/{name}")];
        let cmd = match root {
            true => ctx.cmd("sudo").args(["-n", "smartctl"]).args(args),
            false => ctx.cmd("smartctl").args(args),
        };
        let value: Value = serde_json::from_str(&cmd.capture()?.stdout)?;
        // The two lowest bits mean it could not look at the drive at all.
        match value["smartctl"]["exit_status"].as_u64() {
            Some(code) if code & 3 == 0 => Ok(value),
            _ => bail!("smartctl cannot read it"),
        }
    };
    let mut found = vec![];
    let (mut root, mut asked) = (false, false);
    for name in &names {
        let mut value = read(root, name);
        if value.is_err() && !asked {
            asked = true;
            root = ctx.cmd("sudo").args(["-n", "true"]).ok() || asks_for_root(ctx)?;
            if root {
                value = read(true, name);
            }
        }
        found.push(match value {
            Ok(value) => drive(name, &value),
            Err(_) if !root => {
                Check::new("drives", name, State::NotChecked, "reading its status needs root")
            }
            Err(error) => Check::new("drives", name, State::NotChecked, format!("{error:#}")),
        });
    }
    Ok(found)
}

fn asks_for_root(ctx: &Ctx) -> Result<bool> {
    let can_ask = ctx.ui.has_terminal() && !ctx.ui.is_json() && !ctx.opts.dry_run;
    let question = "Reading drive status needs root and changes nothing. Use sudo smartctl?";
    Ok(can_ask && ctx.ui.confirm(question)? && ctx.sudo("-v").status()? == 0)
}

fn drive(name: &str, value: &Value) -> Check {
    let name = match value["model_name"].as_str() {
        Some(model) => format!("{name} ({model})"),
        None => name.into(),
    };
    let Some(passed) = value["smart_status"]["passed"].as_bool() else {
        return Check::new("drives", name, State::NotChecked, "it reports no SMART status");
    };
    let mut bad = vec![];
    if !passed {
        bad.push("it says it is failing; back up now".to_owned());
    }
    for sector in value["ata_smart_attributes"]["table"].as_array().into_iter().flatten() {
        let raw = sector["raw"]["value"].as_u64().unwrap_or(0);
        if raw > 0 && sector["id"].as_u64().is_some_and(|id| BAD_SECTORS.contains(&id)) {
            bad.push(format!("{} is {raw}", sector["name"].as_str().unwrap_or("bad sectors")));
        }
    }
    let nvme = &value["nvme_smart_health_information_log"];
    if let Some(errors) = nvme["media_errors"].as_u64().filter(|errors| *errors > 0) {
        bad.push(count(errors, "media error"));
    }
    let used = nvme["percentage_used"].as_u64();
    if let Some(used) = used.filter(|used| *used >= 90) {
        bad.push(format!("{used}% of its rated life is used"));
    }
    if !bad.is_empty() {
        return Check::new("drives", name, State::Problem, bad.join(", "));
    }
    let mut good = vec!["healthy".to_owned()];
    good.extend(used.map(|used| format!("{used}% of its rated life used")));
    good.extend(value["temperature"]["current"].as_u64().map(|degrees| format!("{degrees} °C")));
    Check::new("drives", name, State::Ok, good.join(", "))
}

fn btrfs(ctx: &Ctx) -> Result<Vec<Check>> {
    let mounts = fs::read_to_string(ctx.paths.system("/proc/self/mounts"))?;
    let (mut seen, mut found) = (BTreeSet::new(), vec![]);
    for line in mounts.lines() {
        let fields: Vec<_> = line.split(' ').collect();
        let [device, place, "btrfs", ..] = fields[..] else { continue };
        if !seen.insert(device.to_owned()) {
            continue;
        }
        let args = ["--format", "json", "device", "stats", &place.replace("\\040", " ")];
        let stats = ctx.cmd("btrfs").args(args).text().and_then(|text| {
            let value: Value = serde_json::from_str(&text)?;
            value["device-stats"].as_array().cloned().ok_or_else(|| anyhow!("btrfs gave no counts"))
        });
        let stats = match stats {
            Ok(stats) => stats,
            Err(error) => {
                found.push(Check::new("btrfs", place, State::NotChecked, format!("{error:#}")));
                continue;
            }
        };
        for stat in stats {
            let name = format!("btrfs on {}", stat["device"].as_str().unwrap_or(device));
            let errors =
                stat.as_object().into_iter().flatten().filter(|(key, _)| key.ends_with("_errs"));
            let errors: Vec<_> = errors
                // Some versions write the counts as text.
                .map(|(key, value)| (key, value.as_u64().or_else(|| value.as_str()?.parse().ok())))
                .filter(|(_, count)| *count != Some(0))
                .map(|(key, count)| {
                    let kind = key.trim_end_matches("_errs").replace('_', " ");
                    count.map_or(format!("{kind} errors unknown"), |count| {
                        format!("{count} {kind} errors")
                    })
                })
                .collect();
            found.push(match errors.is_empty() {
                true => Check::new("btrfs", name, State::Ok, "no errors"),
                false => Check::new("btrfs", name, State::Problem, errors.join(", ")),
            });
        }
    }
    Ok(found)
}

fn space(ctx: &Ctx) -> Result<Vec<Check>> {
    let mut cmd = ctx.cmd("df").args(["-B1", "--output=source,size,avail,target"]);
    for kind in ["tmpfs", "devtmpfs", "efivarfs", "overlay", "squashfs"] {
        cmd = cmd.args(["-x", kind]);
    }
    let output = cmd.env("LC_ALL", "C").capture()?;
    let images = read_only(ctx);
    let mut seen = BTreeSet::new();
    let mut found = vec![];
    // A network drive that is away makes df fail, but the rest is still listed.
    for line in output.stdout.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let Some(source) = fields.next() else { continue };
        let mut number = || fields.next().and_then(|field| field.parse::<u64>().ok());
        let (Some(size), Some(free)) = (number(), number()) else { continue };
        let place = fields.collect::<Vec<_>>().join(" ");
        if size == 0 || images.contains(&place) || !seen.insert(source.to_owned()) {
            continue;
        }
        let low = free < size / 10 && free < PLENTY;
        let detail = format!("{} free of {}", Size(free), Size(size));
        let state = if low { State::Problem } else { State::Ok };
        found.push(Check::new("space", format!("space on {place}"), state, detail));
    }
    if found.is_empty() {
        bail!("df lists no drives");
    }
    Ok(found)
}

/// Mounted app and disc images are always full, and nothing on them can go.
fn read_only(ctx: &Ctx) -> BTreeSet<String> {
    let mounts = fs::read_to_string(ctx.paths.system("/proc/mounts")).unwrap_or_default();
    let mounts = mounts.lines().filter_map(|line| {
        let mut fields = line.split(' ').skip(1);
        let (place, _, options) = (fields.next()?, fields.next()?, fields.next()?);
        options.split(',').any(|option| option == "ro").then(|| place.replace("\\040", " "))
    });
    mounts.collect()
}

fn services(ctx: &Ctx) -> Result<Vec<Check>> {
    let mut found = vec![];
    for (whose, scope) in [("system", "--system"), ("your", "--user")] {
        let args = [scope, "list-units", "--failed", "--plain", "--no-legend"];
        let name = format!("{whose} services");
        found.push(match ctx.cmd("systemctl").args(args).lines() {
            Ok(lines) if lines.is_empty() => Check::new("services", name, State::Ok, "none failed"),
            Ok(lines) => {
                let units: Vec<_> =
                    lines.iter().filter_map(|line| line.split_whitespace().next()).collect();
                Check::new("services", name, State::Problem, format!("failed: {}", units.join(", ")))
            }
            Err(error) => Check::new("services", name, State::NotChecked, format!("{error:#}")),
        });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use lm_core::testkit::Sandbox;

    use super::*;

    fn healthy() -> Sandbox {
        let sandbox = Sandbox::new();
        sandbox.write("root/sys/block/nvme0n1/size", "1");
        sandbox.write("root/sys/block/loop0/size", "1");
        sandbox.write(
            "root/proc/self/mounts",
            "/dev/x / btrfs rw 0 0\n/dev/x /home btrfs rw 0 0\nt /tmp tmpfs rw\n",
        );
        sandbox.fake(
            "smartctl",
            &smart(r#""nvme_smart_health_information_log":{"percentage_used":3,"media_errors":0}"#),
        );
        sandbox.fake(
            "btrfs",
            r#"echo '{"device-stats":[{"device":"/dev/x","devid":"1","write_io_errs":"0"}]}'"#,
        );
        sandbox.fake("df", "echo header; echo '/dev/x 1000 500 /'; echo '/dev/x 1000 500 /home'");
        sandbox
    }

    fn smart(rest: &str) -> String {
        format!(
            r#"echo '{{"smartctl":{{"exit_status":0}},"model_name":"Disk","smart_status":{{"passed":true}},{rest}}}'"#
        )
    }

    fn states(sandbox: &Sandbox) -> Vec<State> {
        let ctx = sandbox.ctx();
        let mut checks = drives(&ctx).unwrap();
        checks.extend(btrfs(&ctx).unwrap());
        checks.extend(space(&ctx).unwrap());
        checks.extend(services(&ctx).unwrap());
        checks.iter().map(|check| check.state).collect()
    }

    #[test]
    fn a_healthy_machine_has_no_problems() {
        let sandbox = healthy();
        assert_eq!(states(&sandbox), [State::Ok; 5]);
        assert_eq!(run(&sandbox.ctx()).unwrap(), Exit::Ok);
        assert_eq!(sandbox.calls("sudo"), Vec::<String>::new(), "root is only used when it is needed");
    }

    #[test]
    fn every_kind_of_problem_is_reported() {
        use State::{Ok as Good, Problem};
        let sandbox = healthy();
        sandbox.fake(
            "smartctl",
            &smart(r#""ata_smart_attributes":{"table":[{"id":5,"name":"R","raw":{"value":2}}]}"#),
        );
        assert_eq!(states(&sandbox)[0], Problem);
        sandbox.fake("smartctl", &smart(r#""x":0"#).replace("true", "false"));
        assert_eq!(states(&sandbox)[0], Problem);
        sandbox.fake("btrfs", r#"echo '{"device-stats":[{"device":"/dev/x","corruption_errs":4}]}'"#);
        sandbox.fake("df", "echo header; echo '/dev/x 1000 50 /my disk'; exit 1");
        sandbox
            .fake("systemctl", "[[ $1 == --user ]] && echo 'a.service loaded failed failed A'; exit 0");
        assert_eq!(states(&sandbox), [Problem, Problem, Problem, Good, Problem]);
        assert_eq!(run(&sandbox.ctx()).unwrap(), Exit::Problems);
    }

    #[test]
    fn a_full_read_only_image_is_no_problem() {
        let sandbox = healthy();
        let lists = "echo header; echo '/dev/x 1000 500 /'; echo 'app 1000 0 /tmp/an app'";
        sandbox.fake("df", lists);
        let space = || space(&sandbox.ctx()).unwrap().iter().map(|c| c.state).collect::<Vec<_>>();
        let mounts =
            |options: &str| format!("/dev/x / btrfs rw 0 0\napp /tmp/an\\040app fuse.x {options} 0 0\n");
        sandbox.write("root/proc/mounts", &mounts("rw,root=1"));
        assert_eq!(space(), [State::Ok, State::Problem]);
        sandbox.write("root/proc/mounts", &mounts("ro,nosuid"));
        assert_eq!(space(), [State::Ok]);
    }

    #[test]
    fn what_cannot_be_checked_is_said_and_is_no_problem() {
        let sandbox = healthy();
        sandbox.fake("smartctl", r#"echo '{"smartctl":{"exit_status":2}}'"#);
        sandbox.fake("sudo", "exit 1");
        sandbox.fake("btrfs", "exit 1");
        sandbox.fake("systemctl", "exit 1");
        assert_eq!(states(&sandbox)[..2], [State::NotChecked; 2]);
        assert_eq!(run(&sandbox.ctx()).unwrap(), Exit::Ok);
        if !std::path::Path::new("/usr/bin/smartctl").exists() {
            sandbox.without("smartctl");
            assert!(drives(&sandbox.ctx()).unwrap()[0].detail.contains("pacman -S smartmontools"));
        }
    }

    #[test]
    fn a_drive_that_needs_root_is_read_with_sudo_when_no_password_is_needed() {
        let sandbox = healthy();
        let script = smart(r#""x":0"#);
        sandbox.fake("smartctl", &format!("[[ $AS_ROOT ]] || {{ echo '{{}}'; exit 2; }}\n{script}"));
        sandbox.fake("sudo", "shift; AS_ROOT=1 exec \"$@\"");
        assert_eq!(states(&sandbox)[0], State::Ok);
    }
}
