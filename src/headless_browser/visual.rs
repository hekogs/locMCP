use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) struct VisualBaseline {
    id: String,
    page: String,
    frame: String,
    loader: String,
    region: [u32; 4],
    pixels: Vec<u8>,
}

fn cropped(raw: &[u8], region: [u32; 4]) -> Result<Vec<u8>> {
    let mut decoder = png::Decoder::new(raw);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = decoder.read_info().map_err(|e| e.to_string())?;
    if u64::from(r.info().width) * u64::from(r.info().height) > 8_000_000 {
        return Err("PNG exceeds pixel budget".into());
    }
    let mut data = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut data).map_err(|e| e.to_string())?;
    let ch = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Err("Unsupported screenshot pixel format".into()),
    };
    let [x, y, w, h] = region;
    if x.checked_add(w).is_none_or(|n| n > info.width)
        || y.checked_add(h).is_none_or(|n| n > info.height)
        || w == 0
        || h == 0
    {
        return Err("Region outside viewport".into());
    }
    let mut out = Vec::with_capacity((w * h * 3) as usize);
    for row in y..y + h {
        let start = ((row * info.width + x) * ch) as usize;
        for p in data[start..start + (w * ch) as usize].chunks_exact(ch as usize) {
            out.extend_from_slice(&p[..3]);
        }
    }
    Ok(out)
}
fn encode(pixels: &[u8], w: u32, h: u32) -> Result<String> {
    let mut bytes = Vec::new();
    {
        let mut e = png::Encoder::new(&mut bytes, w, h);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()
            .and_then(|mut wr| wr.write_image_data(pixels))
            .map_err(|e| e.to_string())?;
    }
    let encoded = STANDARD.encode(bytes);
    if encoded.len() > 5 * 1024 * 1024 {
        return Err("Screenshot exceeds limit".into());
    }
    Ok(encoded)
}

impl Browser {
    pub(super) fn owned_window_link(&mut self, args: &Value) -> Result<Value> {
        let (page, session) = self.page(args)?;
        self.frame(&session)?;
        if self.cdp.explorer_id().is_none() {
            return Ok(json!({"page_id":page,"window_id":null,"code":"NO_INTERACTIVE_WINDOW"}));
        }
        let target = self
            .cdp
            .call("Browser.getWindowForTarget", json!({"targetId":page}), None)?;
        let id = target["windowId"]
            .as_i64()
            .ok_or("Chromium window unavailable")?;
        let all = self.cdp.call("Target.getTargets", json!({}), None)?;
        for t in all["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["type"] == "page")
        {
            let other = field(t, "targetId")?;
            if other != page
                && self.cdp.call(
                    "Browser.getWindowForTarget",
                    json!({"targetId":other}),
                    None,
                )?["windowId"]
                    .as_i64()
                    != Some(id)
            {
                return Ok(
                    json!({"page_id":page,"window_id":null,"code":"AMBIGUOUS_BROWSER_WINDOW"}),
                );
            }
        }
        let mut candidates = self.cdp.owned_explorer_windows()?.into_iter().filter(|w| {
            use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
            let mut class = [0u16; 64];
            let n = unsafe { GetClassNameW(w.hwnd, class.as_mut_ptr(), class.len() as i32) };
            n > 0 && String::from_utf16_lossy(&class[..n as usize]) == "Chrome_WidgetWin_1"
        });
        let Some(w) = candidates.next() else {
            return Ok(json!({"page_id":page,"window_id":null,"code":"WINDOW_NOT_FOUND"}));
        };
        if candidates.next().is_some() {
            return Ok(json!({"page_id":page,"window_id":null,"code":"AMBIGUOUS_BROWSER_WINDOW"}));
        }
        Ok(json!({"page_id":page,"window_id":null,"_owned_window":[w.hwnd as usize,w.pid]}))
    }
    fn visual_rect(
        &mut self,
        page: &str,
        session: &str,
        frame: &str,
        loader: &str,
        args: &Value,
        reference: &str,
    ) -> Result<[u32; 4]> {
        let observation = self
            .observation
            .take()
            .ok_or("STALE_OBSERVATION: take a snapshot")?;
        let previous = self.action_scope.take();
        self.action_scope = Some(
            json!({"page_id":page,"frame_id":frame,"loader":loader,"url":observation.url,"action":"visual"}),
        );
        let checked = (|| {
            if observation.page != page
                || observation.frame != frame
                || observation.loader != loader
                || observation.when.elapsed() > Duration::from_secs(15)
            {
                return Err("STALE_OBSERVATION: take a root-page snapshot".into());
            }
            let (id, _, _) = self.validate_reference(&observation, session, reference, false)?;
            let res = self.cdp.call(
                "DOM.getBoxModel",
                json!({"backendNodeId":id}),
                Some(session),
            )?;
            let q = res["model"]["border"]
                .as_array()
                .filter(|p| p.len() == 8)
                .ok_or("No visible box")?;
            let mut rect = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for point in q.as_chunks::<2>().0 {
                let x = point[0].as_f64().ok_or("Invalid bounds")?;
                let y = point[1].as_f64().ok_or("Invalid bounds")?;
                rect = [
                    rect[0].min(x),
                    rect[1].min(y),
                    rect[2].max(x),
                    rect[3].max(y),
                ];
            }
            let [x, y, r, b] = [
                rect[0].floor().max(0.) as u32,
                rect[1].floor().max(0.) as u32,
                rect[2].ceil().min(self.viewport.0 as f64).max(0.) as u32,
                rect[3].ceil().min(self.viewport.1 as f64).max(0.) as u32,
            ];
            if r <= x || b <= y {
                return Err("Element outside viewport".into());
            }
            Ok([x, y, r - x, b - y])
        })();
        self.observation = Some(observation);
        self.action_scope = previous;
        let _ = args;
        checked
    }
    pub(super) fn visual_capture(&mut self, args: &Value) -> Result<Value> {
        if args["full_page"] == true {
            return Err("Region, annotation and comparisons require viewport mode".into());
        }
        if !args["region"].is_null() && !args["reference"].is_null() {
            return Err("Specify a region or one element, not both".into());
        }
        let (page, session) = self.page(args)?;
        let (_, frame, loader) = self.frame(&session)?;
        if (!args["reference"].is_null() || !args["annotate"].is_null())
            && self
                .observation
                .as_ref()
                .and_then(|o| o.refs.get(field(args, "observation_id").unwrap_or("")))
                .is_none()
        {
            return Err("STALE_OBSERVATION: screenshot needs fresh root-page refs".into());
        }
        let mut region = [0, 0, self.viewport.0, self.viewport.1];
        if let Some(r) = args["region"].as_object() {
            for (i, n) in ["x", "y", "width", "height"].iter().enumerate() {
                region[i] = r
                    .get(*n)
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or("Invalid region")?;
            }
        }
        if let Some(reference) = args["reference"].as_str() {
            region = self.visual_rect(&page, &session, &frame, &loader, args, reference)?;
        }
        let [x, y, w, h] = region;
        if w == 0
            || h == 0
            || x.checked_add(w).is_none_or(|n| n > self.viewport.0)
            || y.checked_add(h).is_none_or(|n| n > self.viewport.1)
        {
            return Err("Region outside viewport".into());
        }
        let mut marks = Vec::new();
        if let Some(refs) = args["annotate"].as_array() {
            if refs.len() > 12 {
                return Err("Maximum 12 annotations".into());
            }
            for (i, reference) in refs.iter().enumerate() {
                let reference = reference.as_str().ok_or("Invalid reference")?;
                let rect = self.visual_rect(&page, &session, &frame, &loader, args, reference)?;
                marks.push((i + 1, reference, rect));
            }
        }
        let result = self.cdp.call(
            "Page.captureScreenshot",
            json!({"format":"png","fromSurface":true,"captureBeyondViewport":false}),
            Some(&session),
        )?;
        if self.frame(&session)?.1 != frame || self.frame(&session)?.2 != loader {
            return Err("Document changed during capture".into());
        }
        let raw = STANDARD
            .decode(field(&result, "data")?)
            .map_err(|e| e.to_string())?;
        let mut pixels = cropped(&raw, region)?;
        let mut metadata = json!({"page_id":page,"region":region});
        if let Some(id) = args["compare_to"].as_str() {
            let base = self
                .visual_baseline
                .as_ref()
                .filter(|old| {
                    old.id == id
                        && old.page == page
                        && old.frame == frame
                        && old.loader == loader
                        && old.region == region
                })
                .ok_or("No matching baseline for this page document and region")?;
            let mut changed = 0;
            let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
            for (i, (a, b)) in base
                .pixels
                .as_chunks::<3>()
                .0
                .iter()
                .zip(pixels.as_chunks::<3>().0.iter())
                .enumerate()
            {
                if a != b {
                    changed += 1;
                    let px = i as u32 % w;
                    let py = i as u32 / w;
                    left = left.min(px);
                    top = top.min(py);
                    right = right.max(px + 1);
                    bottom = bottom.max(py + 1);
                }
            }
            metadata["comparison"] = json!({"changed_pixels":changed,"total_pixels":w*h,"changed_bounds":(changed>0).then(||[x+left,y+top,right-left,bottom-top])});
        }
        if args["save_baseline"] == true {
            let id = uuid::Uuid::new_v4().simple().to_string();
            self.visual_baseline = Some(VisualBaseline {
                id: id.clone(),
                page,
                frame,
                loader,
                region,
                pixels: pixels.clone(),
            });
            metadata["baseline_id"] = json!(id);
        }
        let mut annotations = Vec::new();
        for (n, reference, [left, top, width, height]) in marks {
            let r = (left + width).min(x + w);
            let b = (top + height).min(y + h);
            let l = left.max(x);
            let t = top.max(y);
            if r <= l || b <= t {
                continue;
            }
            let (l, r, t, b) = (l - x, r - x, t - y, b - y);
            let mut paint = |cx: u32, cy: u32, rgb: [u8; 3]| {
                if cx < w && cy < h {
                    let p = ((cy * w + cx) * 3) as usize;
                    pixels[p..p + 3].copy_from_slice(&rgb);
                }
            };
            for cx in l..r {
                paint(cx, t, [255, 185, 0]);
                paint(cx, b - 1, [255, 185, 0]);
            }
            for cy in t..b {
                paint(l, cy, [255, 185, 0]);
                paint(r - 1, cy, [255, 185, 0]);
            }
            let glyphs = [
                0b111101101101111u16,
                0b010110010010111,
                0b111001111100111,
                0b111001111001111,
                0b101101111001001,
                0b111100111001111,
                0b111100111101111,
                0b111001001001001,
                0b111101111101111,
                0b111101111001111,
            ];
            for (j, digit) in n.to_string().bytes().enumerate() {
                for dy in 0..5u32 {
                    for dx in 0..3u32 {
                        let on = glyphs[(digit - b'0') as usize] & (1 << (14 - dy * 3 - dx)) != 0;
                        for yy in 0..2 {
                            for xx in 0..2 {
                                paint(
                                    l + 2 + j as u32 * 8 + dx * 2 + xx,
                                    t + 2 + dy * 2 + yy,
                                    if on { [0, 0, 0] } else { [255, 185, 0] },
                                );
                            }
                        }
                    }
                }
            }
            annotations
                .push(json!({"number":n,"reference":reference,"region":[left,top,width,height]}));
        }
        metadata["annotations"] = json!(annotations);
        Ok(
            json!({"type":"image","mimeType":"image/png","data":encode(&pixels,w,h)?,"_visual":metadata}),
        )
    }
}
