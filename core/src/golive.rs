//! Where a stream on Studio's encoder goes: which platforms `stream_start`
//! has the encoder send to (docs/ENCODER.md, Send). Over MCP, none.

use crate::ops::Args;
use crate::platform;
use crate::project::{Result, Via};
use crate::store;

/// Why a stream goes to no platform, for the reply's `record_only`.
const OVER_MCP: &str = "this stream records only: over MCP a stream never goes on air, so start it from the window or the CLI to go live";
const ASKED: &str = "this stream records only, as asked";
const AS_STARTED: &str = "this stream records only, as it was started";
const NONE_ON: &str = "this stream records only: no platform is on";

/// The platforms to send to, in config.toml's order, and when there's none,
/// why. `saved` is what a live stream was started with: an encoder started
/// again sends there unless told otherwise.
pub(crate) fn choose(
    a: &Args,
    via: Via,
    saved: Option<&[String]>,
) -> Result<(Vec<String>, Option<&'static str>)> {
    let asked = a.has("platforms").then(|| a.list("platforms"));
    if via == Via::Mcp {
        return Ok((vec![], Some(OVER_MCP)));
    }
    if a.flag("record_only") {
        return match asked {
            Some(p) if !p.is_empty() => {
                Err("record_only connects no platform, so leave platforms out".into())
            }
            _ => Ok((vec![], Some(ASKED))),
        };
    }
    let on: Vec<String> = platform::platforms_of(&store::read_config()?)?
        .into_iter()
        .filter(|p| p.on)
        .map(|p| p.name)
        .collect();
    match (asked, saved) {
        (Some(names), _) => {
            if let Some(n) = names.iter().find(|n| !on.contains(n)) {
                return Err(match &on[..] {
                    [] => format!("{n:?} isn't a platform that's on; none is"),
                    _ => format!(
                        "{n:?} isn't a platform that's on; there's {}",
                        on.join(", ")
                    ),
                });
            }
            let picked: Vec<String> = on.into_iter().filter(|p| names.contains(p)).collect();
            let why = picked.is_empty().then_some(ASKED);
            Ok((picked, why))
        }
        (None, Some(s)) => Ok((s.to_vec(), s.is_empty().then_some(AS_STARTED))),
        (None, None) => {
            let why = on.is_empty().then_some(NONE_ON);
            Ok((on, why))
        }
    }
}
