//! Image occlusion (Anki 23.10+): a cloze note type whose deletions are
//! shapes over an image, such as
//! `{{c1::image-occlusion:rect:left=.1:top=.2:width=.3:height=.1:oi=1}}`.
//!
//! The cloze filter emits the same `<div class="cloze" data-shape=…>` markup
//! Anki does (add-ons and custom templates read it). Then, on a side that has
//! Anki's `#image-occlusion-container`, the shapes are drawn as an SVG over
//! the image, in Rust, so the masks are there in the first frame with no
//! canvas script. Coordinates are fractions of the image size, so the SVG
//! scales with it. A small script stands in for Anki's
//! `anki.imageOcclusion.setup()`: it corrects rotated shapes and text labels
//! for the image's aspect ratio and wires up the "Toggle masks" button.

use super::{Side, escape};

const ACTIVE_FILL: &str = "#ff8e8e";
const INACTIVE_FILL: &str = "#ffeba2";
const BORDER: &str = "#212121";
const HIGHLIGHT_BORDER: &str = "#ff8e8e";

/// The hidden div the cloze filter leaves for one occlusion shape.
pub(super) fn cloze_div(spec: &str, ordinals: &str, active: bool, side: Side) -> String {
    // `c0` shapes (text labels) belong to every card and are always drawn.
    let always = ordinals.split(',').any(|o| o == "0");
    let class = match (active || always, side) {
        _ if always => "cloze",
        (true, Side::Question(())) => "cloze",
        (true, Side::Answer) => "cloze-highlight",
        (false, _) => "cloze-inactive",
    };
    let mut parts = spec.split(':');
    let shape = parts.next().unwrap_or("");
    let mut attrs = String::new();
    if matches!(shape, "rect" | "ellipse" | "polygon" | "text") {
        attrs.push_str(&format!(r#" data-shape="{shape}""#));
    }
    for part in parts {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let name = match k {
            "left" | "top" | "angle" | "fill" | "width" | "height" | "rx" | "ry" | "points"
            | "text" | "scale" => k,
            "oi" => "occludeinactive",
            "fs" => "font-size",
            _ => continue,
        };
        if !v.is_empty() {
            attrs.push_str(&format!(r#" data-{name}="{}""#, escape(v)));
        }
    }
    format!(r#"<div class="{class}" data-ordinal="{ordinals}"{attrs}></div>"#)
}

/// One shape read back from the rendered divs.
struct Shape {
    class: String,
    attrs: Vec<(String, String)>,
}

impl Shape {
    fn get(&self, k: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }

    fn num(&self, k: &str) -> f64 {
        self.get(k).and_then(|v| v.parse().ok()).unwrap_or(0.0)
    }
}

/// Draw the occlusion masks on a finished side, if it is an occlusion card.
pub(super) fn render(html: &str) -> String {
    let Some(container) = html
        .find(r#"id="image-occlusion-container""#)
        .or_else(|| html.find("id=image-occlusion-container"))
    else {
        return html.to_owned();
    };
    let shapes = read_shapes(html);
    let svg = svg(&shapes);
    let mut out = String::with_capacity(html.len() + svg.len() + SETUP.len() + STYLE.len());
    out.push_str(STYLE);
    out.push_str(SETUP);
    if let Some(canvas) = html.find("<canvas id=\"image-occlusion-canvas\"></canvas>") {
        out.push_str(&html[..canvas]);
        out.push_str(&svg);
        out.push_str(&html[canvas + "<canvas id=\"image-occlusion-canvas\"></canvas>".len()..]);
    } else if let Some(img) = html[container..].find("<img").map(|i| container + i)
        && let Some(end) = html[img..].find('>').map(|i| img + i + 1)
    {
        out.push_str(&html[..end]);
        out.push_str(&svg);
        out.push_str(&html[end..]);
    } else {
        out.push_str(html);
    }
    // Templates call setup themselves; this covers ones that don't.
    out.push_str("<script>anki.imageOcclusion.setup()</script>");
    out
}

fn read_shapes(html: &str) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<div class=\"cloze") {
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        let tag = &rest[start + 5..start + end];
        rest = &rest[start + end..];
        let attrs = parse_attrs(tag);
        let class = attrs
            .iter()
            .find(|(k, _)| k == "class")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        if attrs.iter().any(|(k, _)| k == "data-shape") {
            shapes.push(Shape { class, attrs });
        }
    }
    shapes
}

/// `name="value"` pairs of a tag we wrote ourselves.
fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag;
    while let Some(eq) = rest.find("=\"") {
        let name = rest[..eq].trim().to_owned();
        let Some(len) = rest[eq + 2..].find('"') else {
            break;
        };
        let value = super::unescape(&rest[eq + 2..eq + 2 + len]);
        out.push((name, value));
        rest = &rest[eq + 2 + len + 1..];
    }
    out
}

fn svg(shapes: &[Shape]) -> String {
    let mut body = String::new();
    for s in shapes {
        let occlude_inactive = s.get("data-occludeinactive") == Some("1");
        if s.get("data-shape") == Some("text") {
            body.push_str(&shape_svg(s, "", "", "text"));
            continue;
        }
        let (fill, stroke, role) = match s.class.as_str() {
            "cloze" => (ACTIVE_FILL.to_owned(), BORDER, "active"),
            "cloze-highlight" => ("none".to_owned(), HIGHLIGHT_BORDER, "highlight"),
            _ if occlude_inactive => (
                s.get("data-fill")
                    .filter(|f| !f.eq_ignore_ascii_case(INACTIVE_FILL))
                    .unwrap_or(INACTIVE_FILL)
                    .to_owned(),
                BORDER,
                "inactive",
            ),
            _ => continue,
        };
        body.push_str(&shape_svg(s, &fill, stroke, role));
    }
    format!(
        r#"<svg class="nx-io" viewBox="0 0 1 1" preserveAspectRatio="none" aria-hidden="true">{body}</svg>"#
    )
}

fn shape_svg(s: &Shape, fill: &str, stroke: &str, role: &str) -> String {
    let (l, t) = (s.num("data-left"), s.num("data-top"));
    // Anki stores angles in steps of 1/10000 of a turn.
    let angle = (s.num("data-angle") % 10000.0) / 10000.0 * 360.0;
    let common = format!(
        r#"data-l="{l}" data-t="{t}" data-a="{angle}" transform="rotate({angle} {l} {t})""#
    );
    let paint = format!(
        r#"fill="{}" stroke="{stroke}" stroke-width="1" vector-effect="non-scaling-stroke""#,
        escape(fill)
    );
    let inner = match s.get("data-shape").unwrap_or("") {
        "rect" => format!(
            r#"<rect x="{l}" y="{t}" width="{}" height="{}" {paint}/>"#,
            s.num("data-width"),
            s.num("data-height")
        ),
        "ellipse" => {
            let (rx, ry) = (s.num("data-rx"), s.num("data-ry"));
            format!(
                r#"<ellipse cx="{}" cy="{}" rx="{rx}" ry="{ry}" {paint}/>"#,
                l + rx,
                t + ry
            )
        }
        "polygon" => format!(
            r#"<polygon points="{}" {paint}/>"#,
            escape(s.get("data-points").unwrap_or(""))
        ),
        "text" => {
            // Labels stay visible when masks are toggled off.
            let scale = s
                .get("data-scale")
                .and_then(|v| v.parse().ok())
                .unwrap_or(1.0);
            let fs = s.get("data-font-size").unwrap_or("");
            let size = fs.parse::<f64>().unwrap_or(0.05);
            let text_fill = s.get("data-fill").unwrap_or("#000000");
            return format!(
                r##"<g class="nx-io-text" data-text="1" data-s="{scale}" data-fs="{}" data-l="{l}" data-t="{t}" data-a="{angle}" transform="rotate({angle} {l} {t}) translate({l} {t}) scale({scale})" font-size="{size}"><text dominant-baseline="hanging" fill="{}" stroke="#ffffff" stroke-width="3" paint-order="stroke" vector-effect="non-scaling-stroke">{}</text></g>"##,
                escape(fs),
                escape(text_fill),
                escape(s.get("data-text").unwrap_or(""))
            );
        }
        _ => return String::new(),
    };
    format!(r#"<g class="nx-io-shape nx-io-{role}" {common}>{inner}</g>"#)
}

const STYLE: &str = "<style>\
#image-occlusion-container{position:relative;display:inline-block;max-width:100%;margin:0 auto;line-height:0}\
#image-occlusion-container img{display:block;max-width:100%;max-height:calc(95vh - 40px);width:auto;height:auto}\
#image-occlusion-canvas{display:none}\
#image-occlusion-container svg.nx-io{position:absolute;top:0;left:0;width:100%;height:100%;overflow:visible;pointer-events:none}\
svg.nx-io.nx-io-off .nx-io-shape{display:none}\
</style>";

/// Stand-in for Anki's `anki.imageOcclusion` reviewer API.
const SETUP: &str = "<script>(function(){var A=window.anki=window.anki||{};if(A.imageOcclusion&&A.imageOcclusion.nexti)return;\
A.imageOcclusion={nexti:true,setup:function(){\
var c=document.getElementById('image-occlusion-container');if(!c)return;\
var img=c.querySelector('img'),svg=c.querySelector('svg.nx-io');if(!svg)return;\
var b=document.getElementById('toggle');\
if(b&&!b.dataset.nx){b.dataset.nx='1';if(svg.querySelector('.nx-io-inactive')){b.addEventListener('click',function(){svg.classList.toggle('nx-io-off')})}else{b.style.display='none'}}\
function fit(){var W=img.naturalWidth,H=img.naturalHeight;if(!W||!H)return;\
svg.setAttribute('viewBox','0 0 '+W+' '+H);\
svg.querySelectorAll('[data-l]').forEach(function(g){var d=g.dataset,l=d.l*W,t=d.t*H,a=+d.a||0,r='rotate('+a+' '+l+' '+t+')';\
if(d.text){g.setAttribute('transform',r+' translate('+l+' '+t+') scale('+(+d.s||1)+')');g.setAttribute('font-size',d.fs?d.fs*H:40)}\
else{g.setAttribute('transform',r+' scale('+W+' '+H+')')}})}\
if(img){if(img.complete)fit();else img.addEventListener('load',fit)}\
}}})()</script>";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloze_divs_match_ankis_markup() {
        assert_eq!(
            cloze_div(
                "rect:left=10.0:top=20:width=30:height=10",
                "1",
                true,
                Side::Question(())
            ),
            r#"<div class="cloze" data-ordinal="1" data-shape="rect" data-left="10.0" data-top="20" data-width="30" data-height="10"></div>"#
        );
        assert!(cloze_div("ellipse:oi=1:fs=.1", "2", false, Side::Answer).contains(
            r#"class="cloze-inactive" data-ordinal="2" data-shape="ellipse" data-occludeinactive="1" data-font-size=".1""#
        ));
        assert!(cloze_div("rect", "1", true, Side::Answer).contains("cloze-highlight"));
    }

    #[test]
    fn draws_masks_over_the_image() {
        let html = format!(
            r#"<div style="display: none">{}{}{}</div><div id="image-occlusion-container"><img src="a.png"><canvas id="image-occlusion-canvas"></canvas></div>"#,
            cloze_div(
                "rect:left=.1:top=.2:width=.3:height=.4:oi=1",
                "1",
                true,
                Side::Question(())
            ),
            cloze_div(
                "ellipse:left=.5:top=.5:rx=.1:ry=.2:oi=1",
                "2",
                false,
                Side::Question(())
            ),
            cloze_div(
                "polygon:left=0:top=0:points=.1,.1 .2,.1 .2,.2",
                "3",
                false,
                Side::Question(())
            ),
        );
        let out = render(&html);
        assert!(!out.contains("<canvas"), "{out}");
        assert!(
            out.contains(r##"<rect x="0.1" y="0.2" width="0.3" height="0.4" fill="#ff8e8e""##),
            "{out}"
        );
        assert!(
            out.contains(r##"<ellipse cx="0.6" cy="0.7" rx="0.1" ry="0.2" fill="#ffeba2""##),
            "{out}"
        );
        // Hide one, guess one: other shapes without oi stay uncovered.
        assert!(!out.contains("<polygon"), "{out}");
        assert!(out.contains("anki.imageOcclusion"));
        // Not an occlusion card: untouched.
        assert_eq!(render("<p>x</p>"), "<p>x</p>");
    }
}
