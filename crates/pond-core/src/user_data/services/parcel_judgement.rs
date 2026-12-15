//! The question the picture model is asked about a parcel candidate, and reading its answer.

use crate::models::services::thought_filter::strip_reasoning;
use crate::user_data::domain::vision::{FractionBox, ParcelVerdict};

/// Fixed so it stays in the KV prefix; the region goes in the user message.
pub const PARCEL_SYSTEM: &str = "\
You check one close-up from a home's doorstep camera, cropped round something new \
in the scene, before the household is told \
that something was delivered or left there.

Answer whether a parcel, a box, a sack, a bag or an envelope has been left at the \
place you are told to look. A person, a pet, a moved chair, a shadow, a change of \
light or a reflection is not a parcel.

Reply with one JSON object and nothing else: \
{\"parcel\": true or false, \"reason\": \"under ten words\"}";

/// Longest reason kept from the model's answer.
const REASON_CHARS: usize = 80;

/// Where to look, in words a small model reads reliably, and the box itself.
pub fn judgement_prompt(region: FractionBox) -> String {
    let (cx, cy) = (region.x + region.w / 2.0, region.y + region.h / 2.0);
    let across = match cx {
        x if x < 1.0 / 3.0 => "left",
        x if x < 2.0 / 3.0 => "middle",
        _ => "right",
    };
    let down = match cy {
        y if y < 1.0 / 3.0 => "top",
        y if y < 2.0 / 3.0 => "centre",
        _ => "bottom",
    };
    format!(
        "Look at the {down} {across} of the picture (x {:.2} to {:.2}, y {:.2} to {:.2}, as \
         fractions of its width and height). Has something been left there?",
        region.x,
        region.x + region.w,
        region.y,
        region.y + region.h
    )
}

fn short(reason: &str) -> String {
    let one_line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line.chars().take(REASON_CHARS).collect()
}

/// The model's answer as a verdict. Anything but a readable `"parcel"` true or false is
/// [`ParcelVerdict::Unchecked`]: a candidate is never dropped on an answer nobody could read.
pub fn read_verdict(reply: &str) -> ParcelVerdict {
    let text = strip_reasoning(reply);
    let object = text
        .find('{')
        .zip(text.rfind('}'))
        .filter(|(start, end)| start < end)
        .and_then(|(start, end)| {
            serde_json::from_str::<serde_json::Value>(&text[start..=end]).ok()
        });
    let Some(object) = object else {
        return ParcelVerdict::Unchecked(format!("unreadable answer: {}", short(&text)));
    };
    let reason = short(object.get("reason").and_then(|r| r.as_str()).unwrap_or(""));
    match object.get("parcel").and_then(serde_json::Value::as_bool) {
        Some(true) => ParcelVerdict::Parcel(reason),
        Some(false) => ParcelVerdict::NotAParcel(reason),
        None => ParcelVerdict::Unchecked(format!("no parcel field: {}", short(&text))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(x: f32, y: f32) -> FractionBox {
        FractionBox {
            x,
            y,
            w: 0.1,
            h: 0.1,
        }
    }

    #[test]
    fn the_system_prompt_shows_the_model_plain_json() {
        assert!(
            PARCEL_SYSTEM.contains(r#"{"parcel": true or false, "reason": "under ten words"}"#),
            "{PARCEL_SYSTEM}"
        );
    }

    #[test]
    fn the_prompt_names_where_to_look_in_words_and_numbers() {
        let prompt = judgement_prompt(region(0.8, 0.85));
        assert!(prompt.contains("bottom right"), "{prompt}");
        assert!(prompt.contains("x 0.80 to 0.90"), "{prompt}");
        assert!(judgement_prompt(region(0.0, 0.0)).contains("top left"));
    }

    #[test]
    fn a_clear_answer_is_read_whatever_surrounds_it() {
        assert_eq!(
            read_verdict("<think>looks like a box</think>{\"parcel\": true, \"reason\": \"brown box on the step\"}"),
            ParcelVerdict::Parcel("brown box on the step".into())
        );
        assert_eq!(
            read_verdict("Sure:\n```json\n{\"parcel\": false, \"reason\": \"a chair\"}\n```"),
            ParcelVerdict::NotAParcel("a chair".into())
        );
    }

    #[test]
    fn an_answer_nobody_can_read_never_drops_a_candidate() {
        for reply in ["", "yes, a parcel", "{\"parcel\": \"maybe\"}", "{not json}"] {
            assert!(
                matches!(read_verdict(reply), ParcelVerdict::Unchecked(_)),
                "{reply:?} -> {:?}",
                read_verdict(reply)
            );
        }
    }
}
