//! The runtime's debug console: text commands sent by the control center's
//! Debug Commands window (or `openvrxctl`) over IPC.
//!
//! Every command acts on the live runtime; commands that would need a
//! capability the runtime does not have say so instead of pretending.

use std::fmt::Write as _;

use openvrx_core::device::{DeviceId, DeviceSnapshot};
use openvrx_ipc::console::COMMANDS;
use openvrx_ipc::Service;

use crate::daemon::Daemon;

fn help() -> String {
    let mut out = String::from("Commands:\n");
    for c in COMMANDS {
        let usage = if c.args.is_empty() { c.name.to_owned() } else { format!("{} {}", c.name, c.args) };
        let _ = writeln!(out, "  {usage:<44} {}", c.help);
    }
    out
}

fn parse_id(arg: Option<&str>) -> Result<DeviceId, String> {
    let arg = arg.ok_or("expected a device id (see `devices`)")?;
    arg.trim_start_matches('#').parse::<u32>().map(DeviceId).map_err(|_| format!("`{arg}` is not a device id"))
}

fn device_line(d: &DeviceSnapshot) -> String {
    let p = d.pose.position;
    format!(
        "#{:<3} {:<18} {:<34} {:<10} {:<9} pos ({:>6.3}, {:>6.3}, {:>6.3}){}",
        d.descriptor.id.0,
        format!("{:?}", d.descriptor.class),
        d.descriptor.model,
        if d.connected { "connected" } else { "offline" },
        if d.pose.result.is_valid() { "tracking" } else { "no pose" },
        p.x,
        p.y,
        p.z,
        d.battery.and_then(|b| b.level).map(|l| format!("  battery {:.0}%", l * 100.0)).unwrap_or_default()
    )
}

fn find(devices: &[DeviceSnapshot], id: DeviceId) -> Result<&DeviceSnapshot, String> {
    devices.iter().find(|d| d.descriptor.id == id).ok_or_else(|| format!("no device #{}", id.0))
}

/// Walk a dotted path in a TOML value.
fn lookup<'a>(value: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    key.split('.').try_fold(value, |v, part| v.get(part))
}

fn lookup_mut<'a>(value: &'a mut toml::Value, key: &str) -> Option<&'a mut toml::Value> {
    key.split('.').try_fold(value, |v, part| v.get_mut(part))
}

/// Parse a console value as a TOML literal (`true`, `0.5`, `"text"`,
/// `[1, 2]`); bare words are taken as strings.
fn parse_value(text: &str) -> toml::Value {
    let doc = format!("v = {text}");
    match toml::from_str::<toml::Table>(&doc) {
        Ok(mut t) => t.remove("v").unwrap_or_else(|| toml::Value::String(text.to_owned())),
        Err(_) => toml::Value::String(text.to_owned()),
    }
}

/// Run one console line.
pub async fn run(service: &Daemon, line: &str) -> Result<String, String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let Some((&cmd, args)) = words.split_first() else {
        return Ok(String::new());
    };
    match cmd.to_ascii_lowercase().as_str() {
        "help" | "?" => Ok(help()),
        "version" => Ok(openvrx_core::logging::build_id()),
        "status" => {
            let (state, devices, uptime, build) = service.status().await;
            Ok(format!(
                "state      {state:?}\nuptime     {uptime:.0} s\ndevices    {devices}\nloop rate  {:.0} Hz\nsimulator  {}\nbuild      {build}",
                service.timing.rate(),
                service.simulation.as_ref().map(|s| s.profile.spec().label).unwrap_or("off"),
            ))
        }
        "devices" => {
            let devices = service.devices().await;
            if devices.is_empty() {
                return Ok("no devices".into());
            }
            Ok(devices.iter().map(device_line).collect::<Vec<_>>().join("\n"))
        }
        "device" => {
            let id = parse_id(args.first().copied())?;
            let devices = service.devices().await;
            let d = find(&devices, id)?;
            let desc = &d.descriptor;
            let mut out = String::new();
            let _ = writeln!(out, "id            #{}", desc.id.0);
            let _ = writeln!(out, "class         {:?}", desc.class);
            let _ = writeln!(out, "model         {}", desc.model);
            let _ = writeln!(out, "manufacturer  {}", desc.manufacturer);
            let _ = writeln!(out, "serial        {}", desc.serial);
            let _ = writeln!(out, "provider      {}", desc.provider);
            let _ = writeln!(out, "tracking      {}", desc.tracking_system);
            let _ = writeln!(out, "handedness    {:?}", desc.handedness);
            let _ = writeln!(out, "render model  {}", desc.appearance.render_model.as_deref().unwrap_or("-"));
            let _ = writeln!(out, "icon set      {} {}", desc.appearance.icon_driver.as_deref().unwrap_or("-"), desc.appearance.icon_key.as_deref().unwrap_or(""));
            let _ = writeln!(out, "connected     {}   activated {}", d.connected, d.activated);
            let _ = writeln!(out, "pose updates  {}", d.pose_updates);
            if let Some(b) = d.battery {
                let level = b.level.map(|l| format!("{:.0}%", l * 100.0)).unwrap_or_else(|| "unknown".into());
                let _ = writeln!(out, "battery       {level}{}", if b.charging { " (charging)" } else { "" });
            }
            if let Some(q) = d.quality {
                let _ = writeln!(
                    out,
                    "quality       confidence {:.2}, jitter {:.2} mm, latency {:.1} ms, {:.0} Hz",
                    q.confidence, q.position_jitter_mm, q.latency_ms, q.observation_rate_hz
                );
            }
            for m in &d.display_modes {
                let _ = writeln!(out, "display mode  {}x{} @ {:.0} Hz", m.width, m.height, m.refresh_hz());
            }
            Ok(out.trim_end().to_owned())
        }
        "poses" => {
            let devices = service.devices().await;
            let only = args.first().map(|a| parse_id(Some(a))).transpose()?;
            let mut out = String::new();
            for d in devices.iter().filter(|d| only.is_none_or(|id| d.descriptor.id == id)) {
                let (p, q) = (d.pose.position, d.pose.orientation);
                let _ = writeln!(
                    out,
                    "#{:<3} pos ({:>7.4}, {:>7.4}, {:>7.4})  rot ({:>6.3}, {:>6.3}, {:>6.3}, {:>6.3})  {:?}",
                    d.descriptor.id.0, p.x, p.y, p.z, q.x, q.y, q.z, q.w, d.pose.result
                );
            }
            if out.is_empty() {
                return Err("no matching device".into());
            }
            Ok(out.trim_end().to_owned())
        }
        "providers" => {
            let info = service.runtime_info().await;
            let mut out = String::new();
            for p in &info.providers {
                let _ = writeln!(out, "{:<14} {:<26} v{:<8} {} device(s){}", p.id, p.name, p.version, p.devices, if p.simulation { "  [simulation]" } else { "" });
            }
            Ok(out.trim_end().to_owned())
        }
        "timing" => {
            let samples = service.timing.recent(1250);
            if samples.len() < 2 {
                return Err("not enough samples yet".into());
            }
            let mut intervals: Vec<f32> = samples.iter().map(|s| s.interval_ms).collect();
            let mut work: Vec<f32> = samples.iter().map(|s| s.work_ms).collect();
            intervals.sort_by(f32::total_cmp);
            work.sort_by(f32::total_cmp);
            let pct = |v: &[f32], p: f32| v[((v.len() - 1) as f32 * p).round() as usize];
            let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
            let span_s = (samples.last().unwrap().at_ms - samples.first().unwrap().at_ms) / 1000.0;
            Ok(format!(
                "{} iterations over {span_s:.1} s ({:.0} Hz)\ninterval  mean {:.3} ms  p50 {:.3}  p99 {:.3}  max {:.3}\nwork      mean {:.3} ms  p50 {:.3}  p99 {:.3}  max {:.3}",
                samples.len(),
                samples.len() as f64 / span_s.max(1e-6),
                mean(&intervals),
                pct(&intervals, 0.5),
                pct(&intervals, 0.99),
                intervals[intervals.len() - 1],
                mean(&work),
                pct(&work, 0.5),
                pct(&work, 0.99),
                work[work.len() - 1],
            ))
        }
        "rescan" => service.rescan_devices().await.map(|()| "rescan requested".into()),
        "activate" => {
            let id = parse_id(args.first().copied())?;
            let on = match args.get(1).map(|s| s.to_ascii_lowercase()) {
                Some(s) if s == "on" || s == "true" || s == "1" => true,
                Some(s) if s == "off" || s == "false" || s == "0" => false,
                _ => return Err("usage: activate <id> on|off".into()),
            };
            service.set_device_activated(id.0, on).await?;
            Ok(format!("device #{} {}", id.0, if on { "activated" } else { "deactivated" }))
        }
        "recenter" => service.reset_seated_origin().map(|()| "seated position reset to the headset's current pose".into()),
        "room" => {
            let room = service.room.current();
            let mut out = String::new();
            let _ = writeln!(out, "origin mode     {:?}", room.origin_mode);
            let _ = writeln!(out, "calibration     {:?}", room.calibration_quality);
            let _ = writeln!(out, "floor height    {}", room.floor_height.map(|f| format!("{f:.3} m")).unwrap_or_else(|| "not calibrated".into()));
            let _ = writeln!(out, "play area       {:.2} x {:.2} m, yaw {:.1} deg", room.play_area_size.x, room.play_area_size.y, room.play_area_yaw.to_degrees());
            let _ = writeln!(out, "boundary        {} points", room.chaperone.len());
            let _ = write!(
                out,
                "seated origin   {}",
                room.seated_origin
                    .map(|o| format!("({:.3}, {:.3}, {:.3}) heading {:.1} deg", o.position.x, o.position.y, o.position.z, o.yaw.to_degrees()))
                    .unwrap_or_else(|| "not set".into())
            );
            Ok(out)
        }
        "config" => {
            let text = service.config_toml().await?;
            let mut value: toml::Value = toml::from_str(&text).map_err(|e| e.to_string())?;
            match (args.first().copied(), args.get(1).copied()) {
                (Some("keys"), _) | (None, _) => {
                    let mut keys = Vec::new();
                    fn walk(prefix: &str, v: &toml::Value, out: &mut Vec<String>) {
                        if let Some(t) = v.as_table() {
                            for (k, child) in t {
                                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                                if child.is_table() {
                                    walk(&key, child, out);
                                } else {
                                    out.push(format!("{key} = {child}"));
                                }
                            }
                        }
                    }
                    walk("", &value, &mut keys);
                    Ok(keys.join("\n"))
                }
                (Some("get"), Some(key)) => lookup(&value, key).map(|v| v.to_string()).ok_or_else(|| format!("no configuration key `{key}`")),
                (Some("set"), Some(key)) => {
                    let raw = args[2..].join(" ");
                    if raw.is_empty() {
                        return Err("usage: config set <key> <value>".into());
                    }
                    let new = parse_value(&raw);
                    let slot = lookup_mut(&mut value, key).ok_or_else(|| format!("no configuration key `{key}`"))?;
                    if std::mem::discriminant(slot) != std::mem::discriminant(&new) {
                        return Err(format!("`{key}` is a {}, not a {}", slot.type_str(), new.type_str()));
                    }
                    *slot = new;
                    let text = toml::to_string_pretty(&value).map_err(|e| e.to_string())?;
                    service.set_config_toml(&text).await?;
                    Ok(format!("{key} = {}", lookup(&value, key).map(|v| v.to_string()).unwrap_or_default()))
                }
                _ => Err("usage: config get <key> | config set <key> <value> | config keys".into()),
            }
        }
        "identify" => {
            let id = parse_id(args.first().copied())?;
            service.identify_device(id.0).await.map(|()| format!("#{} vibrates", id.0))
        }
        "turnoff" => {
            let id = parse_id(args.first().copied())?;
            service.turn_off_device(id.0).await.map(|()| format!("#{}'s driver was asked to turn it off", id.0))
        }
        "bench" => {
            let results = service.run_benchmarks().await?;
            let mut out = String::new();
            for r in results {
                let _ = writeln!(out, "{} {:<34} {} = {:.3} (limit {:.3})", if r.passed { "PASS" } else { "FAIL" }, r.name, r.metric, r.value, r.threshold);
            }
            Ok(out.trim_end().to_owned())
        }
        "report" => service.create_report().await.map(|p| format!("report written to {p}")),
        other => Err(format!("unknown command `{other}`; type `help`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_parse_as_toml_literals() {
        assert_eq!(parse_value("true"), toml::Value::Boolean(true));
        assert_eq!(parse_value("0.25"), toml::Value::Float(0.25));
        assert_eq!(parse_value("3"), toml::Value::Integer(3));
        assert_eq!(parse_value("\"a b\""), toml::Value::String("a b".into()));
        assert_eq!(parse_value("hello"), toml::Value::String("hello".into()));
    }

    #[test]
    fn dotted_lookup() {
        let v: toml::Value = toml::from_str("[tracking.smoothing]\nenabled = true\n").unwrap();
        assert_eq!(lookup(&v, "tracking.smoothing.enabled"), Some(&toml::Value::Boolean(true)));
        assert!(lookup(&v, "tracking.nope").is_none());
    }

    #[test]
    fn help_lists_every_command() {
        let h = help();
        for c in COMMANDS {
            assert!(h.contains(c.name));
        }
    }
}
