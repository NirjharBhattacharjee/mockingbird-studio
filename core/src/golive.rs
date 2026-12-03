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

/// Why a restart over MCP is refused on a stream that has platforms.
const WAS_ON_AIR: &str = "this stream was on air, and over MCP a stream never goes on air: the user starts its encoder again from the window or the CLI";
const NO_KEYS: &str =
    "this stream records only: none of the platforms it's sent to has a stream key";

/// The platforms to send to, in config.toml's order, and when nothing is
/// sent, why. `saved` is what a live stream was started with: an encoder
/// started again sends there unless told otherwise.
pub(crate) fn choose(
    a: &Args,
    via: Via,
    saved: Option<&[String]>,
) -> Result<(Vec<String>, Option<&'static str>)> {
    if via == Via::Mcp {
        return match saved {
            Some(s) if !s.is_empty() => Err(WAS_ON_AIR.into()),
            _ => Ok((vec![], Some(OVER_MCP))),
        };
    }
    let asked = a.has("platforms").then(|| a.list("platforms"));
    if a.flag("record_only") {
        return match asked {
            Some(p) if !p.is_empty() => {
                Err("record_only connects no platform, so leave platforms out".into())
            }
            _ => Ok((vec![], Some(ASKED))),
        };
    }
    let (to, none) = match (asked, saved) {
        (None, Some(s)) => (s.to_vec(), AS_STARTED),
        (asked, _) => {
            let on: Vec<String> = platform::platforms_of(&store::read_config()?)?
                .into_iter()
                .filter(|p| p.on)
                .map(|p| p.name)
                .collect();
            match asked {
                None => (on, NONE_ON),
                Some(names) => {
                    if let Some(n) = names.iter().find(|n| !on.contains(n)) {
                        return Err(match &on[..] {
                            [] => format!("{n:?} isn't a platform that's on; none is"),
                            _ => format!(
                                "{n:?} isn't a platform that's on; there's {}",
                                on.join(", ")
                            ),
                        });
                    }
                    let picked = on.into_iter().filter(|p| names.contains(p)).collect();
                    (picked, ASKED)
                }
            }
        }
    };
    if to.is_empty() {
        return Ok((to, Some(none)));
    }
    for p in &to {
        // Mid-stream, a key that can't be read is tried: its output says
        // why it fails, and the recording starts.
        if platform::has_key(p).or_else(|e| saved.map(|_| true).ok_or(e))? {
            return Ok((to, None));
        }
    }
    match saved {
        // Mid-stream, the recording matters more.
        Some(_) => Ok((to, Some(NO_KEYS))),
        None => Err(format!(
            "no stream key for {}: set one with platform_key_set, or start with record_only",
            to.join(", ")
        )),
    }
}
