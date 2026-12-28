use std::io::Cursor;

use image::{ImageFormat, ImageReader, RgbaImage, imageops};
use resvg::{tiny_skia, usvg};
use tokio::sync::Semaphore;

const PLATFORM: &[u8] = include_bytes!("app-icon.png");
const MAX_BYTES: u64 = 4 * 1024 * 1024;
static RENDERS: Semaphore = Semaphore::const_new(2);

pub async fn png(
    storage: &crate::Storage,
    artifact: uuid::Uuid,
    hash: Option<&str>,
    size: u32,
) -> Vec<u8> {
    let permit = RENDERS
        .acquire()
        .await
        .expect("icon semaphore is never closed");
    let source = if let Some(hash) = hash {
        match storage
            .blobs
            .get(&format!("{}/{hash}", crate::OWNER).into())
            .await
        {
            Ok(blob) if blob.meta.size <= MAX_BYTES => blob.bytes().await.ok(),
            _ => None,
        }
    } else {
        None
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        source
            .as_deref()
            .and_then(|bytes| render(bytes, size))
            .unwrap_or_else(|| fallback(artifact, size))
    })
    .await
    .unwrap_or_else(|_| fallback(artifact, size))
}

fn fallback(artifact: uuid::Uuid, size: u32) -> Vec<u8> {
    let seed = artifact.as_bytes();
    let color = ["#b3c7e6", "#faf5eb", "#9599a2"][usize::from(seed[15] % 3)];
    let mut dots = String::new();
    for i in 0..9 {
        if artifact.as_u128() & (1 << (24 + i)) != 0 {
            let x = 20 + 12 * (i % 3);
            let y = 20 + 12 * (i / 3);
            dots.push_str(&format!(r#"<circle cx="{x}" cy="{y}" r="5"/>"#));
        }
    }
    let source = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
        <rect width="64" height="64" fill="#000"/>
        <g fill="#34353a"><circle cx="20" cy="20" r="5"/><circle cx="32" cy="20" r="5"/><circle cx="44" cy="20" r="5"/>
        <circle cx="20" cy="32" r="5"/><circle cx="32" cy="32" r="5"/><circle cx="44" cy="32" r="5"/>
        <circle cx="20" cy="44" r="5"/><circle cx="32" cy="44" r="5"/><circle cx="44" cy="44" r="5"/></g>
        <g fill="{color}">{dots}</g>
        </svg>"##
    );
    svg(source.as_bytes(), size)
        .unwrap_or_else(|| render(PLATFORM, size).expect("valid platform icon"))
}

fn render(bytes: &[u8], size: u32) -> Option<Vec<u8>> {
    let format = match image::guess_format(bytes) {
        Ok(format @ (ImageFormat::Png | ImageFormat::WebP)) => format,
        Err(_) => return svg(bytes, size),
        _ => return None,
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let icon = reader
        .decode()
        .ok()?
        .resize(size, size, imageops::FilterType::Triangle)
        .into_rgba8();
    let mut square = RgbaImage::new(size, size);
    imageops::replace(
        &mut square,
        &icon,
        ((size - icon.width()) / 2).into(),
        ((size - icon.height()) / 2).into(),
    );
    let mut out = Cursor::new(Vec::new());
    square.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn svg(bytes: &[u8], size: u32) -> Option<Vec<u8>> {
    if bytes.len() > 256 * 1024 {
        return None;
    }
    let doc = usvg::roxmltree::Document::parse_with_options(
        std::str::from_utf8(bytes).ok()?,
        usvg::roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 2048,
        },
    )
    .ok()?;
    // Avoid reference expansion and unbounded intermediate rendering surfaces.
    if doc.descendants().any(|node| {
        node.ancestors().take(33).count() > 32
            || matches!(
                node.tag_name().name(),
                "use" | "image" | "filter" | "pattern" | "marker" | "mask"
            )
    }) {
        return None;
    }
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&doc, &options).ok()?;
    let mut canvas = tiny_skia::Pixmap::new(size, size)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let side = size as f32;
    let scale = side / w.max(h);
    let transform = tiny_skia::Transform::from_scale(scale, scale)
        .post_translate((side - w * scale) / 2., (side - h * scale) / 2.);
    resvg::render(&tree, transform, &mut canvas.as_mut());
    canvas
        .pixels()
        .iter()
        .any(|pixel| pixel.alpha() != 0)
        .then_some(())?;
    canvas.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn renders_stored_blob_or_stable_artifact_fallback() {
        let id = uuid::Uuid::nil();
        assert_ne!(fallback(id, 192), fallback(uuid::Uuid::max(), 192));
        let storage = crate::Storage {
            changes: tokio::sync::broadcast::channel(1).0,
            db: sqlx::PgPool::connect_lazy("postgres://localhost/artifacts").unwrap(),
            blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
        };
        for size in [32, 180, 192, 512] {
            let image = image::load_from_memory(&png(&storage, id, None, size).await)
                .unwrap()
                .into_rgba8();
            assert_eq!(image.dimensions(), (size, size));
        }
        let key = format!("{}/icon", crate::OWNER).into();
        assert_eq!(png(&storage, id, Some("icon"), 32).await, fallback(id, 32));
        storage.blobs.put(&key, "invalid".into()).await.unwrap();
        assert_eq!(png(&storage, id, Some("icon"), 32).await, fallback(id, 32));
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="red"/></svg>"#;
        storage.blobs.put(&key, svg.into()).await.unwrap();
        let bytes = png(&storage, id, Some("icon"), 32).await;
        let image = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn centers_rasters_and_vectors_without_stretching() {
        let mut sources = vec![br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10"><rect width="20" height="10" fill="red"/></svg>"#.to_vec()];
        for format in [ImageFormat::Png, ImageFormat::WebP] {
            let mut bytes = Cursor::new(Vec::new());
            RgbaImage::from_pixel(20, 10, image::Rgba([255, 0, 0, 255]))
                .write_to(&mut bytes, format)
                .unwrap();
            sources.push(bytes.into_inner());
        }
        for source in sources {
            let bytes = render(&source, 32).unwrap();
            let image = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
                .unwrap()
                .into_rgba8();
            assert_eq!(image.dimensions(), (32, 32));
            for (x, y, pixel) in image.enumerate_pixels() {
                let expected = if (8..24).contains(&y) {
                    [255, 0, 0, 255]
                } else {
                    [0; 4]
                };
                assert_eq!(pixel.0, expected, "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn rejects_invalid_oversized_and_external_sources() {
        let mut oversized = Cursor::new(Vec::new());
        RgbaImage::new(2049, 1)
            .write_to(&mut oversized, ImageFormat::Png)
            .unwrap();
        assert!(render(oversized.get_ref(), 32).is_none());
        assert!(render(b"invalid", 32).is_none());
        assert!(render(br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="32" height="32"/><image href="file:///tmp/icon.png"/></svg>"#, 32).is_none());
    }
}
