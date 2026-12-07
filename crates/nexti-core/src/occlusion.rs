//! Image occlusion notes, compatible with Anki 23.10+.
//!
//! An occlusion note is a cloze note whose Occlusion field holds one cloze
//! per shape, such as
//! `{{c1::image-occlusion:rect:left=.1:top=.2:width=.3:height=.1:oi=1}}`.
//! Positions and sizes are fractions of the image's width and height, so
//! masks follow the image at any size. This module turns shapes into that
//! text and back, and provides Anki's stock note type, so every surface
//! (desktop editor, REST, MCP) builds the same notes Anki would.

use serde::{Deserialize, Serialize};

use crate::model::{CardTemplate, FieldDef, LatexConfig, NoteType, NoteTypeId, NoteTypeKind};

/// One mask over the image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Occlusion {
    /// The card this mask is hidden on (cloze number, from 1). Masks with
    /// the same number are guessed together. 0 is a label shown on every card.
    pub ordinal: u32,
    /// Top-left corner, as fractions of the image's width and height.
    pub left: f64,
    pub top: f64,
    /// Rotation in degrees, clockwise, about the top-left corner.
    #[serde(default)]
    pub angle: f64,
    pub shape: Shape,
    /// "Hide all, guess one": also cover this mask on other cards.
    #[serde(default)]
    pub occlude_inactive: bool,
    /// Custom fill colour (CSS), if not the default.
    #[serde(default)]
    pub fill: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shape {
    Rect {
        width: f64,
        height: f64,
    },
    Ellipse {
        rx: f64,
        ry: f64,
    },
    /// Points as fractions of the image size (not relative to left/top).
    Polygon {
        points: Vec<(f64, f64)>,
    },
    Text {
        text: String,
        #[serde(default = "one")]
        scale: f64,
        /// Font size as a fraction of the image height.
        font_size: Option<f64>,
    },
}

fn one() -> f64 {
    1.0
}

/// Anki stores angles in steps of 1/10000 of a turn.
const ANGLE_STEPS: f64 = 10000.0;

/// Anki's number format: up to four decimals, no leading or trailing zeros.
fn num(x: f64) -> String {
    if !x.is_finite() || x == 0.0 {
        return ".0000".into();
    }
    let s = format!("{x:.4}");
    let s = s.trim_end_matches('0');
    let s = s
        .strip_prefix("0.")
        .map(|r| format!(".{r}"))
        .unwrap_or(s.into());
    let s = s.strip_prefix("-0.").map(|r| format!("-.{r}")).unwrap_or(s);
    s.trim_end_matches('.').to_owned()
}

/// Values may not contain the separators of the cloze syntax.
fn clean(s: &str) -> String {
    s.replace([':', '}', '\n'], " ")
}

/// The Occlusion field text for a set of masks, one cloze per mask.
pub fn to_field(occlusions: &[Occlusion]) -> String {
    occlusions
        .iter()
        .map(to_cloze)
        .collect::<Vec<_>>()
        .join("<br>")
}

fn to_cloze(o: &Occlusion) -> String {
    let mut props = vec![
        format!("left={}", num(o.left)),
        format!("top={}", num(o.top)),
    ];
    let stored = ((o.angle.rem_euclid(360.0)) / 360.0 * ANGLE_STEPS).round();
    if stored != 0.0 {
        props.push(format!("angle={stored}"));
    }
    let name = match &o.shape {
        Shape::Rect { width, height } => {
            props.push(format!("width={}", num(*width)));
            props.push(format!("height={}", num(*height)));
            "rect"
        }
        Shape::Ellipse { rx, ry } => {
            props.push(format!("rx={}", num(*rx)));
            props.push(format!("ry={}", num(*ry)));
            "ellipse"
        }
        Shape::Polygon { points } => {
            let pts: Vec<String> = points
                .iter()
                .map(|(x, y)| format!("{},{}", num(*x), num(*y)))
                .collect();
            props.push(format!("points={}", pts.join(" ")));
            "polygon"
        }
        Shape::Text {
            text,
            scale,
            font_size,
        } => {
            props.push(format!("text={}", clean(text)));
            props.push(format!("scale={}", num(*scale)));
            if let Some(fs) = font_size {
                props.push(format!("fs={}", num(*fs)));
            }
            "text"
        }
    };
    if let Some(fill) = &o.fill {
        props.push(format!("fill={}", clean(fill)));
    }
    if o.occlude_inactive {
        props.push("oi=1".into());
    }
    format!(
        "{{{{c{}::image-occlusion:{name}:{}}}}}",
        o.ordinal,
        props.join(":")
    )
}

/// Read the masks back from an Occlusion field. Unknown shapes are skipped.
pub fn parse_field(text: &str) -> Vec<Occlusion> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{c") {
        let after = &rest[start + 3..];
        let Some(colons) = after.find("::") else {
            break;
        };
        let Some(end) = after.find("}}") else {
            break;
        };
        let numbers = &after[..colons];
        let body = if colons < end {
            &after[colons + 2..end]
        } else {
            ""
        };
        rest = &after[end + 2..];
        let Some(spec) = body.strip_prefix("image-occlusion:") else {
            continue;
        };
        for n in numbers.split(',') {
            if let Ok(ordinal) = n.trim().parse()
                && let Some(o) = parse_spec(spec, ordinal)
            {
                out.push(o);
            }
        }
    }
    out
}

fn parse_spec(spec: &str, ordinal: u32) -> Option<Occlusion> {
    let mut parts = spec.split(':');
    let kind = parts.next()?;
    let props: Vec<(&str, &str)> = parts.filter_map(|p| p.split_once('=')).collect();
    let get = |k: &str| props.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
    let f = |k: &str| get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let shape = match kind {
        "rect" => Shape::Rect {
            width: f("width"),
            height: f("height"),
        },
        "ellipse" => Shape::Ellipse {
            rx: f("rx"),
            ry: f("ry"),
        },
        "polygon" => Shape::Polygon {
            points: get("points")
                .unwrap_or("")
                .split(' ')
                .filter_map(|p| {
                    let (x, y) = p.split_once(',')?;
                    Some((x.parse().ok()?, y.parse().ok()?))
                })
                .collect(),
        },
        "text" => Shape::Text {
            text: get("text").unwrap_or("").to_owned(),
            scale: get("scale").and_then(|v| v.parse().ok()).unwrap_or(1.0),
            font_size: get("fs").and_then(|v| v.parse().ok()),
        },
        _ => return None,
    };
    Some(Occlusion {
        ordinal,
        left: f("left"),
        top: f("top"),
        angle: (f("angle") % ANGLE_STEPS) / ANGLE_STEPS * 360.0,
        shape,
        occlude_inactive: get("oi") == Some("1"),
        fill: get("fill").map(str::to_owned),
    })
}

/// Field order of the stock note type (Anki's, too).
pub const FIELDS: [&str; 5] = ["Occlusion", "Image", "Header", "Back Extra", "Comments"];

/// Anki's stock "Image Occlusion" note type. Notes made with it import into
/// Anki as image occlusion notes and study the same in both apps.
pub fn stock_note_type() -> NoteType {
    let front = r#"{{#Header}}<div>{{Header}}</div>{{/Header}}
<div style="display: none">{{cloze:Occlusion}}</div>
<div id="err"></div>
<div id="image-occlusion-container">
    {{Image}}
    <canvas id="image-occlusion-canvas"></canvas>
</div>
<script>
try {
    anki.imageOcclusion.setup();
} catch (exc) {
    document.getElementById("err").innerHTML = `Error loading image occlusion. Is your Anki version up to date?<br><br>${exc}`;
}
</script>
"#;
    let back = format!(
        "{front}\n<div><button id=\"toggle\">Toggle Masks</button></div>\n{{{{#Back Extra}}}}<div>{{{{Back Extra}}}}</div>{{{{/Back Extra}}}}\n"
    );
    NoteType {
        id: NoteTypeId::new(),
        name: "Image Occlusion".into(),
        kind: NoteTypeKind::Cloze,
        fields: FIELDS.iter().map(|f| FieldDef::named(*f)).collect(),
        templates: vec![CardTemplate {
            name: "Image Occlusion".into(),
            front: front.into(),
            back,
            browser_front: String::new(),
            browser_back: String::new(),
            target_deck: None,
        }],
        css: "#image-occlusion-canvas {\n    --inactive-shape-color: #ffeba2;\n    --active-shape-color: #ff8e8e;\n    --inactive-shape-border: 1px #212121;\n    --active-shape-border: 1px #212121;\n    --highlight-shape-color: #ff8e8e00;\n    --highlight-shape-border: 1px #ff8e8e;\n}\n\n.card {\n    font-family: arial;\n    font-size: 20px;\n    text-align: center;\n    color: black;\n    background-color: white;\n}\n".into(),
        sort_field: 0,
        latex: LatexConfig::default(),
    }
}

/// True when a note type looks like an image occlusion type (Anki's or a
/// copy of it): a cloze type whose template has the occlusion container.
pub fn is_occlusion_type(nt: &NoteType) -> bool {
    nt.kind == NoteTypeKind::Cloze
        && nt
            .templates
            .first()
            .is_some_and(|t| t.front.contains("image-occlusion-container"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CardContext, card_ordinals, render_card};

    fn rect(ordinal: u32, left: f64) -> Occlusion {
        Occlusion {
            ordinal,
            left,
            top: 0.25,
            angle: 0.0,
            shape: Shape::Rect {
                width: 0.3,
                height: 0.1,
            },
            occlude_inactive: true,
            fill: None,
        }
    }

    #[test]
    fn numbers_match_ankis_format() {
        assert_eq!(num(0.0), ".0000");
        assert_eq!(num(0.25), ".25");
        assert_eq!(num(0.12345), ".1235");
        assert_eq!(num(1.0), "1");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(-0.5), "-.5");
    }

    #[test]
    fn round_trips_every_shape() {
        let all = vec![
            rect(1, 0.1),
            Occlusion {
                ordinal: 2,
                left: 0.5,
                top: 0.5,
                angle: 45.0,
                shape: Shape::Ellipse { rx: 0.1, ry: 0.2 },
                occlude_inactive: false,
                fill: Some("#00ff00".into()),
            },
            Occlusion {
                ordinal: 3,
                left: 0.1,
                top: 0.1,
                angle: 0.0,
                shape: Shape::Polygon {
                    points: vec![(0.1, 0.1), (0.2, 0.1), (0.2, 0.2)],
                },
                occlude_inactive: true,
                fill: None,
            },
            Occlusion {
                ordinal: 0,
                left: 0.4,
                top: 0.8,
                angle: 0.0,
                shape: Shape::Text {
                    text: "Label".into(),
                    scale: 1.0,
                    font_size: Some(0.05),
                },
                occlude_inactive: false,
                fill: None,
            },
        ];
        let field = to_field(&all);
        assert!(field.starts_with(
            "{{c1::image-occlusion:rect:left=.1:top=.25:width=.3:height=.1:oi=1}}<br>{{c2::image-occlusion:ellipse:left=.5:top=.5:angle=1250:rx=.1:ry=.2:fill=#00ff00}}"
        ), "{field}");
        assert_eq!(parse_field(&field), all);
        // Anki's multi-card form puts one mask on several cards.
        let multi = parse_field("{{c1,2::image-occlusion:rect:left=.1:top=.1:width=.1:height=.1}}");
        assert_eq!(multi.iter().map(|o| o.ordinal).collect::<Vec<_>>(), [1, 2]);
        for bad in [
            "{{c1::",
            "{{c1::text}}",
            "{{c1::image-occlusion:star:left=1}}",
        ] {
            assert!(parse_field(bad).is_empty());
        }
    }

    #[test]
    fn stock_note_type_makes_studyable_cards() {
        let nt = stock_note_type();
        assert!(is_occlusion_type(&nt));
        let fields: Vec<String> = vec![
            to_field(&[rect(1, 0.1), rect(2, 0.5)]),
            r#"<img src="heart.png">"#.into(),
            String::new(),
            String::new(),
            String::new(),
        ];
        assert_eq!(card_ordinals(&nt, &fields), [0, 1]);
        let c = render_card(&CardContext {
            note_type: &nt,
            fields: &fields,
            tags: &[],
            deck: "D",
            ordinal: 1,
            flag: 0,
        });
        assert!(
            c.question.contains("<svg class=\"nx-io\""),
            "{}",
            c.question
        );
        assert!(!c.is_empty());
    }
}
