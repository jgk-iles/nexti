//! Spike probe: render a card HTML file with Blitz (no JS) to PNG and time it.
use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{DocumentConfig, util::Color};
use blitz_html::HtmlDocument;
use blitz_net::Provider;
use blitz_paint::paint_scene;
use blitz_traits::shell::{ColorScheme, Viewport};
use peniko::{Fill, kurbo::Rect};
use std::{sync::Arc, time::Instant};

fn render(html: &str, base: &str, width: u32, scale: f32, net: &Arc<Provider>) -> (Vec<u8>, u32, u32, [f64; 3]) {
    let t0 = Instant::now();
    let mut doc = HtmlDocument::from_html(
        html,
        DocumentConfig {
            base_url: Some(base.to_string()),
            net_provider: Some(Arc::clone(net) as _),
            viewport: Some(Viewport::new((width as f32 * scale) as u32, (600.0 * scale) as u32, scale, ColorScheme::Light)),
            ..Default::default()
        },
    );
    loop {
        doc.resolve(0.0);
        if net.is_empty() { break; }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let t1 = Instant::now();
    doc.as_mut().resolve(0.0);
    let t2 = Instant::now();
    let h = doc.as_ref().root_element().final_layout().size.height as f64;
    let rw = (width as f32 * scale) as u32;
    let rh = (h.max(600.0 * scale as f64).min(4000.0)) as u32;
    let buf = render_to_buffer::<VelloCpuImageRenderer, _>(
        |scene| {
            scene.fill(Fill::NonZero, Default::default(), Color::WHITE, Default::default(),
                &Rect::new(0.0, 0.0, rw as f64, rh as f64), AntiAliasing::Enabled);
            paint_scene(scene, doc.as_mut(), scale as f64, rw, rh, 0, 0);
        },
        rw, rh,
    );
    let t3 = Instant::now();
    let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1000.0;
    (buf, rw, rh, [ms(t0, t1), ms(t1, t2), ms(t2, t3)])
}

#[tokio::main]
async fn main() {
    let path = std::path::Path::new(&std::env::args().nth(1).expect("html path")).canonicalize().unwrap();
    let out = std::env::args().nth(2).expect("png out");
    let html = std::fs::read_to_string(&path).unwrap();
    let base = url::Url::from_file_path(&path).unwrap().to_string();
    let net = Arc::new(Provider::new(None));
    // cold
    let (buf, w, h, t) = render(&html, &base, 600, 2.0, &net);
    // warm: 20 runs
    let mut sums = [0.0; 3];
    let n = 20;
    for _ in 0..n {
        let (_, _, _, t) = render(&html, &base, 600, 2.0, &net);
        for i in 0..3 { sums[i] += t[i]; }
    }
    println!("{} cold parse+load={:.1}ms style+layout={:.1}ms paint={:.1}ms | warm avg parse={:.1} layout={:.1} paint(cpu)={:.1}",
        path.file_name().unwrap().to_string_lossy(), t[0], t[1], t[2], sums[0]/n as f64, sums[1]/n as f64, sums[2]/n as f64);
    let f = std::fs::File::create(out).unwrap();
    let mut enc = png::Encoder::new(f, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().unwrap();
    wr.write_image_data(&buf).unwrap();
}
