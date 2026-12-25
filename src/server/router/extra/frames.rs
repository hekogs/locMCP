use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
#[derive(Default)]
pub(super) struct Images {
    bytes: usize,
    images: Vec<Value>,
    stamps: Vec<Value>,
}
impl Images {
    pub(super) fn push(&mut self, bytes: &[u8], stamp: Value) -> R<()> {
        self.bytes += bytes.len();
        if self.bytes > 12 << 20 {
            return Err(
                "PNG response exceeds 12 MiB. Use fewer frames or a smaller window.".into(),
            );
        }
        self.images
            .push(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(bytes)}));
        self.stamps.push(stamp);
        Ok(())
    }
    pub(super) fn attach(self, result: &mut Value) {
        result["frames"] = Value::Array(self.stamps);
        result["frame_images"] = Value::Array(self.images);
    }
}
fn settings(a: &Value) -> R<(u64, u64)> {
    let count = num(a, "count", 0, 8)?;
    let interval = num(a, "interval_ms", 0, 5000)?;
    if count < 2 || interval < 50 || (count - 1) * interval > 10000 {
        return Err("Use 2..8 frames, 50..5000 ms apart, spanning at most 10 s".into());
    }
    Ok((count, interval))
}
pub(super) async fn series(x: &Access, a: &Value) -> R<Value> {
    let (count, interval) = settings(a)?;
    let c = x.client(string(a, "session_id")?)?;
    let mut images = Images::default();
    let start = Instant::now();
    let mut next = start;
    for index in 0..count {
        tokio::time::sleep_until(next.into()).await;
        x.check()?;
        let now = Instant::now();
        let data = vision::grab(&c).await?;
        x.check()?;
        if !c.active() {
            return Err("Session revoked".into());
        }
        images.push(&data,json!({"index":index+1,"start_ms":now.duration_since(start).as_millis(),"capture_ms":now.elapsed().as_millis()}))?;
        next = now + Duration::from_millis(interval);
    }
    let mut result = json!({"count":count,"interval_ms":interval});
    images.attach(&mut result);
    Ok(result)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Condition {
    changed: bool,
    percent: u64,
}
impl Condition {
    pub(super) fn read(a: &Value, key: &str) -> R<Option<Self>> {
        let Some(c) = a.get(key) else { return Ok(None) };
        let changed = match c["condition"].as_str() {
            Some("changed") => true,
            Some("unchanged") => false,
            _ => return Err("Expected changed or unchanged".into()),
        };
        let percent = num(c, "percent", 0, 100)?;
        if percent == 0 {
            return Err("Use percent 1..100".into());
        }
        Ok(Some(Self { changed, percent }))
    }
    pub(super) fn matches(self, ratio: f64) -> bool {
        (ratio >= self.percent as f64) == self.changed
    }
}
pub(super) struct Sample {
    size: [u8; 8],
    pixels: Vec<[u8; 3]>,
}
impl Sample {
    pub(super) fn read(bmp: &[u8]) -> R<Self> {
        if bmp.len() < 58 || !bmp.starts_with(b"BM") {
            return Err("Empty frame".into());
        }
        let pixels = bmp[54..].as_chunks::<4>().0;
        let stride = pixels.len().div_ceil(65536);
        Ok(Self {
            size: bmp[18..26].try_into().unwrap(),
            pixels: pixels
                .iter()
                .step_by(stride)
                .map(|p| [p[0], p[1], p[2]])
                .collect(),
        })
    }
    pub(super) fn diff(&self, bmp: &[u8]) -> R<f64> {
        let other = Self::read(bmp)?;
        if self.size != other.size || self.pixels.len() != other.pixels.len() {
            return Err("Window size changed".into());
        }
        let n = self
            .pixels
            .iter()
            .zip(other.pixels)
            .filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 12))
            .count();
        Ok(100. * n as f64 / self.pixels.len() as f64)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_and_conditions() {
        assert_eq!(
            settings(&json!({"count":3,"interval_ms":5000})).unwrap(),
            (3, 5000)
        );
        for a in [
            json!({"count":9,"interval_ms":50}),
            json!({"count":4,"interval_ms":5000}),
            json!({"count":2,"interval_ms":49}),
        ] {
            assert!(settings(&a).is_err())
        }
        let mut bmp = vec![0; 62];
        bmp[..2].copy_from_slice(b"BM");
        let initial = Sample::read(&bmp).unwrap();
        bmp[54] = 12;
        assert_eq!(initial.diff(&bmp).unwrap(), 0.);
        bmp[54] = 13;
        let ratio = initial.diff(&bmp).unwrap();
        assert_eq!(ratio, 50.);
        assert!(
            Condition::read(
                &json!({"verify":{"condition":"changed","percent":50}}),
                "verify"
            )
            .unwrap()
            .unwrap()
            .matches(ratio)
        );
        bmp[18] = 1;
        assert!(initial.diff(&bmp).is_err());
        let mut images = Images::default();
        images.push(&[1], json!(1)).unwrap();
        images.push(&[2], json!(2)).unwrap();
        let mut result = json!({});
        images.attach(&mut result);
        assert_eq!(result["frames"], json!([1, 2]));
        assert_eq!(result["frame_images"][1]["data"], "Ag==");
    }
}
