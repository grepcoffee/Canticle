//! Render PDF pages into full-screen image backgrounds.

use std::path::Path;

use anyhow::Result;
use proworship_model::Show;

#[cfg(not(target_os = "macos"))]
pub fn pdf_to_show(_path: &Path, _title: &str, _media_dir: &Path) -> Result<Show> {
    anyhow::bail!("PDF import is available on macOS")
}

#[cfg(target_os = "macos")]
pub use macos::pdf_to_show;

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::show_builder::{append_slide, new_show};
    use anyhow::{ensure, Context};
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    use std::ptr::{null, null_mut, NonNull};

    type Object = *const c_void;

    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    struct Size {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    struct Rect {
        origin: Point,
        size: Size,
    }
    #[repr(C)]
    struct Transform {
        a: f64,
        b: f64,
        c: f64,
        d: f64,
        tx: f64,
        ty: f64,
    }

    const CROP_BOX: i32 = 1;
    const RGBX: u32 = 5; // kCGImageAlphaNoneSkipLast, default byte order
    const WIDTH: u32 = 1920;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: Object,
            bytes: *const u8,
            length: isize,
            is_directory: u8,
        ) -> Object;
        fn CFRelease(object: Object);
        fn CFDataGetBytePtr(data: Object) -> *const u8;
        fn CFDataGetLength(data: Object) -> isize;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPDFDocumentCreateWithURL(url: Object) -> Object;
        fn CGPDFDocumentGetNumberOfPages(document: Object) -> usize;
        fn CGPDFDocumentGetPage(document: Object, page_number: usize) -> Object;
        fn CGPDFDocumentRelease(document: Object);
        fn CGPDFPageGetBoxRect(page: Object, box_type: i32) -> Rect;
        fn CGPDFPageGetRotationAngle(page: Object) -> i32;
        fn CGPDFPageGetDrawingTransform(
            page: Object,
            box_type: i32,
            rect: Rect,
            rotate: i32,
            preserve_aspect_ratio: bool,
        ) -> Transform;
        fn CGColorSpaceCreateDeviceRGB() -> Object;
        fn CGColorSpaceRelease(space: Object);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: Object,
            bitmap_info: u32,
        ) -> Object;
        fn CGContextSetRGBFillColor(ctx: Object, red: f64, green: f64, blue: f64, alpha: f64);
        fn CGContextFillRect(ctx: Object, rect: Rect);
        fn CGContextScaleCTM(ctx: Object, sx: f64, sy: f64);
        fn CGContextConcatCTM(ctx: Object, transform: Transform);
        fn CGContextDrawPDFPage(ctx: Object, page: Object);
        fn CGContextRelease(ctx: Object);
        fn CGBitmapContextCreateImage(ctx: Object) -> Object;
        fn CGImageGetDataProvider(image: Object) -> Object;
        fn CGDataProviderCopyData(provider: Object) -> Object;
        fn CGImageRelease(image: Object);
    }

    struct OwnedObject(NonNull<c_void>, unsafe extern "C" fn(Object));

    impl OwnedObject {
        fn from_create(ptr: Object, release: unsafe extern "C" fn(Object)) -> Option<Self> {
            NonNull::new(ptr.cast_mut()).map(|ptr| Self(ptr, release))
        }

        fn as_ptr(&self) -> Object {
            self.0.as_ptr()
        }
    }

    impl Drop for OwnedObject {
        fn drop(&mut self) {
            // All instances own a non-null object returned by a Create/Copy function.
            unsafe { (self.1)(self.as_ptr()) }
        }
    }

    pub fn pdf_to_show(path: &Path, title: &str, media_dir: &Path) -> Result<Show> {
        let path = path.canonicalize()?;
        let path = path.as_os_str().as_bytes();
        // The input bytes live through URL creation. The document and color space live
        // through rendering. Each borrowed page is owned by the document.
        unsafe {
            let url = OwnedObject::from_create(
                CFURLCreateFromFileSystemRepresentation(
                    null(),
                    path.as_ptr(),
                    path.len().try_into()?,
                    0,
                ),
                CFRelease,
            )
            .context("Could not create a URL for the PDF")?;
            let document = OwnedObject::from_create(
                CGPDFDocumentCreateWithURL(url.as_ptr()),
                CGPDFDocumentRelease,
            )
            .context("Could not open the PDF")?;
            let pages = CGPDFDocumentGetNumberOfPages(document.as_ptr());
            ensure!(pages > 0, "The PDF has no readable pages");
            let space =
                OwnedObject::from_create(CGColorSpaceCreateDeviceRGB(), CGColorSpaceRelease)
                    .context("Could not create an RGB color space")?;
            let mut show = new_show(title, "pdf");
            for index in 1..=pages {
                let page = CGPDFDocumentGetPage(document.as_ptr(), index);
                ensure!(!page.is_null(), "Could not open PDF page {index}");
                let file = media_dir.join(format!("page-{index}.png"));
                render(page, space.as_ptr(), &file)
                    .with_context(|| format!("Could not render PDF page {index}"))?;
                append_slide(
                    &mut show,
                    None,
                    None,
                    Vec::new(),
                    Some((&file, &format!("Page {index}"))),
                );
            }
            Ok(show)
        }
    }

    fn rect(width: f64, height: f64) -> Rect {
        Rect {
            origin: Point { x: 0.0, y: 0.0 },
            size: Size { width, height },
        }
    }

    /// `page` and `space` are live CoreGraphics objects of the specified types.
    unsafe fn render(page: Object, space: Object, dest: &Path) -> Result<()> {
        let Size {
            mut width,
            mut height,
        } = CGPDFPageGetBoxRect(page, CROP_BOX).size;
        if CGPDFPageGetRotationAngle(page).rem_euclid(180) == 90 {
            std::mem::swap(&mut width, &mut height);
        }
        ensure!(
            width.is_finite() && width > 0.0 && height.is_finite() && height > 0.0,
            "Invalid page size"
        );
        let scale = f64::from(WIDTH) / width;
        let pixel_height = (height * scale).round().max(1.0);
        ensure!(
            pixel_height <= 16_384.0,
            "The page is too tall to render at {WIDTH} pixels wide"
        );
        let pixel_height = pixel_height as u32;
        let stride = WIDTH as usize * 4;
        let context = OwnedObject::from_create(
            CGBitmapContextCreate(
                null_mut(),
                WIDTH as usize,
                pixel_height as usize,
                8,
                stride,
                space,
                RGBX,
            ),
            CGContextRelease,
        )
        .context("Could not allocate a page bitmap")?;
        let ctx = context.as_ptr();
        CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
        CGContextFillRect(ctx, rect(f64::from(WIDTH), f64::from(pixel_height)));
        CGContextScaleCTM(ctx, scale, scale);
        CGContextConcatCTM(
            ctx,
            CGPDFPageGetDrawingTransform(page, CROP_BOX, rect(width, height), 0, true),
        );
        CGContextDrawPDFPage(ctx, page);

        let bitmap = OwnedObject::from_create(CGBitmapContextCreateImage(ctx), CGImageRelease)
            .context("Could not read the page bitmap")?;
        let provider = CGImageGetDataProvider(bitmap.as_ptr());
        ensure!(!provider.is_null(), "The page bitmap has no data provider");
        let data = OwnedObject::from_create(CGDataProviderCopyData(provider), CFRelease)
            .context("Could not copy the page pixels")?;
        let length = stride * pixel_height as usize;
        let bytes = CFDataGetBytePtr(data.as_ptr());
        ensure!(
            !bytes.is_null() && CFDataGetLength(data.as_ptr()) == length as isize,
            "Invalid page bitmap"
        );
        // The data object owns these bytes. PNG receives packed RGB, dropping RGBX padding.
        let pixels: Vec<_> = std::slice::from_raw_parts(bytes, length)
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();
        image::save_buffer_with_format(
            dest,
            &pixels,
            WIDTH,
            pixel_height,
            image::ColorType::Rgb8,
            image::ImageFormat::Png,
        )?;
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use crate::{file::TestDir, import_file};
    use proworship_model::LayoutCursor;
    use std::fmt::Write;

    #[test]
    fn renders_a_multipage_pdf_with_rotated_pages_and_opaque_backgrounds() {
        let root = TestDir::new();
        let path = root.0.join("Slides.pdf");
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = vec![0];
        let drawing = "1 0 0 rg 0 27 96 27 re f\n";
        for (index, object) in [
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 96 54] /Contents 5 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 96 54] /Rotate 90 /Contents 5 0 R >>"
                .into(),
            format!(
                "<< /Length {} >>\nstream\n{drawing}endstream",
                drawing.len()
            ),
        ]
        .iter()
        .enumerate()
        {
            offsets.push(pdf.len());
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
        }
        let xref = pdf.len();
        writeln!(pdf, "xref\n0 {}\n0000000000 65535 f ", offsets.len()).unwrap();
        for offset in &offsets[1..] {
            writeln!(pdf, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            pdf,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len()
        )
        .unwrap();
        std::fs::write(&path, pdf).unwrap();

        let imported = import_file(&path, &root.0.join("media")).unwrap();
        assert!(!imported.lyrics);
        let show = imported.show;
        let slides = LayoutCursor::new(&show).unwrap().resolve_all(&show);
        assert_eq!(slides.len(), 2);
        let page = |index: usize| {
            image::open(
                show.media[slides[index].background.unwrap()]
                    .path
                    .as_ref()
                    .unwrap(),
            )
            .unwrap()
            .to_rgb8()
        };
        let first = page(0);
        assert_eq!(first.dimensions(), (1920, 1080));
        assert_eq!(first.get_pixel(960, 270).0, [255, 0, 0]);
        assert_eq!(first.get_pixel(960, 810).0, [255, 255, 255]);
        assert_eq!(page(1).dimensions(), (1920, 3413));
    }
}
