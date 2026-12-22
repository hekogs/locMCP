use super::*;
use crate::{agent_bridge::Client, agent_feedback::call};
use base64::{Engine, engine::general_purpose::STANDARD};
type Pixel = [u8; 3];
struct Frame {
    w: usize,
    h: usize,
    p: Vec<Pixel>,
}
fn decode(data: &[u8]) -> R<Frame> {
    let mut d = png::Decoder::new(data);
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().map_err(|e| e.to_string())?;
    let (w, h) = r.info().size();
    if w as u64 * h as u64 > 12_000_000 || w > 16384 || h > 16384 {
        return Err("PNG dimensions exceed limit".into());
    }
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
    if info.width != w || info.height != h {
        return Err("Static PNG required".into());
    }
    let channels = info.color_type.samples();
    let p = buf[..info.buffer_size()]
        .chunks_exact(channels)
        .map(|b| {
            if channels < 3 {
                [b[0]; 3]
            } else {
                [b[0], b[1], b[2]]
            }
        })
        .collect();
    Ok(Frame {
        w: w as usize,
        h: h as usize,
        p,
    })
}
impl Frame {
    fn crop(&self, [x, y, w, h]: [usize; 4], scale: usize) -> R<Value> {
        if scale == 0
            || w == 0
            || h == 0
            || x + w > self.w
            || y + h > self.h
            || w * h * scale * scale > 12_000_000
        {
            return Err("Crop outside window or too large".into());
        }
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, (w * scale) as u32, (h * scale) as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            let mut pixels = Vec::with_capacity(w * h * scale * scale * 3);
            for j in 0..h * scale {
                for i in 0..w * scale {
                    pixels.extend_from_slice(&self.p[(y + j / scale) * self.w + x + i / scale]);
                }
            }
            writer
                .write_image_data(&pixels)
                .map_err(|e| e.to_string())?;
        }
        if bytes.len() > 12 << 20 {
            return Err("Choose a smaller region".into());
        }
        Ok(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(bytes)}))
    }
    fn diff(&self, b: &Frame) -> Option<[usize; 4]> {
        if (self.w, self.h) != (b.w, b.h) {
            return Some([0, 0, self.w, self.h]);
        }
        let (mut x, mut y, mut r, mut d) = (self.w, self.h, 0, 0);
        for (i, (a, b)) in self.p.iter().zip(&b.p).enumerate() {
            if a != b {
                let (u, v) = (i % self.w, i / self.w);
                x = x.min(u);
                y = y.min(v);
                r = r.max(u + 1);
                d = d.max(v + 1)
            }
        }
        (r > 0).then(|| [x, y, r - x, d - y])
    }
    fn find(&self, t: &Frame, tol: u8) -> R<Vec<[usize; 2]>> {
        let mut found = vec![];
        if self.w < t.w || self.h < t.h {
            return Ok(found);
        }
        let mut budget = 48_000_000;
        let same = |a: Pixel, b: Pixel| a.into_iter().zip(b).all(|(u, v)| u.abs_diff(v) <= tol);
        for y in 0..=self.h - t.h {
            'next: for x in 0..=self.w - t.w {
                let mid = (t.h / 2) * t.w + t.w / 2;
                if !same(self.p[(y + t.h / 2) * self.w + x + t.w / 2], t.p[mid]) {
                    continue;
                }
                for (i, c) in t.p.iter().enumerate() {
                    budget -= 1;
                    if budget <= 0 {
                        return Err(
                            "Ambiguous or expensive template; use a more distinctive crop".into(),
                        );
                    }
                    if !same(self.p[(y + i / t.w) * self.w + x + i % t.w], *c) {
                        continue 'next;
                    }
                }
                found.push([x + t.w / 2, y + t.h / 2]);
                if found.len() == 16 {
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }
    fn mark(&mut self, x: usize, y: usize, id: usize) {
        let glyphs = [
            0x7b6f, 0x2492, 0x73e7, 0x73cf, 0x5bc9, 0x79cf, 0x79ef, 0x7249, 0x7bef, 0x7bcf,
        ];
        let s = id.to_string();
        for j in 0..14 {
            for i in 0..s.len() * 8 + 3 {
                if x + i >= self.w || y + j >= self.h {
                    continue;
                }
                let ink = if (2..12).contains(&j) && i >= 2 && (i - 2) % 8 < 6 {
                    s.as_bytes().get((i - 2) / 8).is_some_and(|c| {
                        glyphs[(c - b'0') as usize]
                            & (1 << (14 - ((j - 2) / 2 * 3 + (i - 2) % 8 / 2)))
                            != 0
                    })
                } else {
                    false
                };
                self.p[(y + j) * self.w + x + i] = if ink { [255; 3] } else { [181, 38, 15] };
            }
        }
    }
}
pub(super) async fn grab(c: &Client) -> R<Vec<u8>> {
    if !c.screenshots() {
        return Err("Window screenshot permission required".into());
    }
    let v = call(c, "agent_screenshot".into(), json!({})).await?;
    if !c.active() {
        return Err("Session revoked".into());
    }
    STANDARD
        .decode(v["data"].as_str().ok_or("No image")?)
        .map_err(|e| e.to_string())
}
pub(super) async fn locate(x: &Access, c: &Client, a: &Value, wait: bool) -> R<Value> {
    let (w, p) = x.target(string(a, "template")?)?;
    let t = decode(&w.artifact_bytes(&p, 4 << 20)?)?;
    if t.p.len() > 1_000_000 {
        return Err("Use a smaller PNG template".into());
    }
    let tol = num(a, "tolerance", 0, 40)? as u8;
    let deadline = Instant::now() + Duration::from_millis(num(a, "timeout_ms", 5000, 20000)?);
    loop {
        x.check()?;
        let frame = decode(&grab(c).await?)?;
        let hits = frame.find(&t, tol)?;
        let met = hits.is_empty() == (a["absent"] == true);
        if !wait || met || Instant::now() >= deadline {
            return Ok(
                json!({"centers":hits,"condition_met":met,"limit":16,"width":frame.w,"height":frame.h}),
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
pub(super) async fn run(x: &Access, c: &Client, n: &str, a: &Value) -> R<Value> {
    if matches!(n, "agent_visual_find" | "agent_visual_wait") {
        return locate(x, c, a, n == "agent_visual_wait").await;
    }
    let raw = grab(c).await?;
    if n == "agent_screenshot_save" {
        let path = string(a, "path")?;
        if !path.to_lowercase().ends_with(".png") {
            return Err("PNG path required".into());
        }
        return x.write(path, &raw);
    }
    let mut f = decode(&raw)?;
    if n == "agent_screen_diff" {
        let mut store = x.server.extensions.frames.lock().map_err(|_| "Busy")?;
        let key = string(a, "session_id")?;
        if store.len() >= 4 && !store.contains_key(key) {
            store.clear()
        }
        let mut result = json!({"baseline":true});
        if a["reset"] != true
            && let Some(last) = store.get(key)
        {
            let rect = f.diff(&decode(last)?);
            result = json!({"changed":rect.is_some(),"region":rect});
            if let Some(r) = rect {
                result["image"] = f.crop(r, 1)?
            }
        }
        store.insert(key.to_owned(), raw);
        return Ok(result);
    }
    if n == "agent_screen_annotate" {
        let tree = call(c, "agent_snapshot".into(), json!({"limit":200})).await?;
        let [ox, oy, _, _]: [i32; 4] =
            serde_json::from_value(tree["window_bounds"].clone()).map_err(|_| "Missing bounds")?;
        let mut legend = vec![];
        for node in tree["nodes"].as_array().ok_or("No nodes")? {
            if node["actions"].as_array().is_none_or(Vec::is_empty) {
                continue;
            }
            if let Ok([l, t, r, b]) = serde_json::from_value::<[i32; 4]>(node["bounds"].clone()) {
                let (u, v) = (
                    l.saturating_sub(ox).max(0) as usize,
                    t.saturating_sub(oy).max(0) as usize,
                );
                if u >= f.w || v >= f.h || r <= ox || b <= oy {
                    continue;
                }
                let id = legend.len() + 1;
                f.mark(u, v, id);
                legend.push(json!({"number":id,"reference":node["reference"],"name":node["name"],"role":node["role"]}))
            }
        }
        return Ok(json!({"elements":legend,"image":f.crop([0,0,f.w,f.h],1)?}));
    }
    let mut rect = [0; 4];
    for (i, k) in ["x", "y", "width", "height"].iter().enumerate() {
        rect[i] = num(a, k, if i < 2 { 0 } else { 1 }, 16384)? as usize
    }
    let [u, v, w, h] = rect;
    if u + w > f.w || v + h > f.h || w * h == 0 {
        return Err("Invalid region".into());
    }
    if n == "agent_zoom" {
        return Ok(json!({"region":rect,"image":f.crop(rect,num(a,"scale",2,6)? as usize)?}));
    }
    let mut sum = [0u64; 3];
    for row in v..v + h {
        for p in &f.p[row * f.w + u..row * f.w + u + w] {
            for i in 0..3 {
                sum[i] += p[i] as u64
            }
        }
    }
    let rgb = sum.map(|v| v / (w * h) as u64);
    Ok(json!({"rgb":rgb,"hex":format!("#{:02X}{:02X}{:02X}",rgb[0],rgb[1],rgb[2])}))
}
#[test]
fn regions_and_template() {
    let a = Frame {
        w: 3,
        h: 2,
        p: vec![[1; 3]; 6],
    };
    let mut b = decode(
        &STANDARD
            .decode(a.crop([0, 0, 3, 2], 1).unwrap()["data"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(a.diff(&b), None);
    b.p[4] = [9; 3];
    assert_eq!(a.diff(&b), Some([1, 1, 1, 1]));
    assert_eq!(
        b.find(
            &Frame {
                w: 1,
                h: 1,
                p: vec![[9; 3]]
            },
            0
        )
        .unwrap(),
        vec![[1, 1]]
    );
}
