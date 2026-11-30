//! PDF pages rendered by PDFKit into egui textures, shown in a scrolling
//! column.

use std::path::Path;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_pdf_kit::{PDFDisplayBox, PDFDocument};

pub struct Pdf {
    doc: Retained<PDFDocument>,
    pages: Vec<TextureHandle>,
    /// The pixel width `pages` were rendered at.
    width: usize,
}

impl Pdf {
    pub fn open(path: &Path) -> Result<Self, String> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // SAFETY: a plain init with a file URL.
        let doc = unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &url) }
            .ok_or_else(|| format!("PDFKit can't open {}", path.display()))?;
        Ok(Self {
            doc,
            pages: Vec::new(),
            width: 0,
        })
    }

    pub fn page_count(&self) -> usize {
        // SAFETY: a getter on a live document.
        unsafe { self.doc.pageCount() }
    }

    /// Page `index` (from 0) on white, `width` pixels wide, or narrower if
    /// that would make either side longer than `max_side` pixels (the GPU's
    /// texture limit).
    pub fn render_page(&self, index: usize, width: usize, max_side: usize) -> Option<ColorImage> {
        // SAFETY: getters on a live document and page.
        let page = unsafe { self.doc.pageAtIndex(index) }?;
        let bounds = unsafe { page.boundsForBox(PDFDisplayBox::CropBox) };
        // PDFKit draws a page turned by its rotation, so a quarter turn
        // swaps the sides.
        let (w, h) = match unsafe { page.rotation() }.rem_euclid(180) {
            90 => (bounds.size.height, bounds.size.width),
            _ => (bounds.size.width, bounds.size.height),
        };
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let max = max_side as f64;
        let scale = (width as f64 / w).min(max / h).min(max / w);
        let width = (w * scale).round() as usize;
        let height = (h * scale).round() as usize;
        super::draw_rgba(width, height, |ctx| {
            CGContext::set_rgb_fill_color(Some(ctx), 1.0, 1.0, 1.0, 1.0);
            CGContext::fill_rect(
                Some(ctx),
                NSRect::new(NSPoint::ZERO, NSSize::new(width as f64, height as f64)),
            );
            CGContext::scale_ctm(Some(ctx), scale, scale);
            // SAFETY: `ctx` is a live bitmap context.
            unsafe { page.drawWithBox_toContext(PDFDisplayBox::CropBox, ctx) };
        })
    }

    /// Every page, one under the other, as wide as the space given.
    // ponytail: renders all pages up front and again on resize; render only
    // the visible rows if long PDFs turn up.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let points = ui.available_width();
        let width = (points * ui.ctx().pixels_per_point()).round() as usize;
        if width != self.width {
            self.width = width;
            let max_side = ui.ctx().input(|i| i.max_texture_side);
            self.pages = (0..self.page_count())
                .filter_map(|i| {
                    let image = self.render_page(i, width, max_side)?;
                    Some(ui.ctx().load_texture(
                        format!("pdf-page-{i}"),
                        image,
                        TextureOptions::LINEAR,
                    ))
                })
                .collect();
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for page in &self.pages {
                let size = page.size_vec2() * (points / page.size_vec2().x);
                // A page capped by `max_side` is stretched back to full width.
                ui.image((page.id(), size));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-page PDF, 200 × 100 points, with a black square in its top-left
    /// quarter.
    fn tiny_pdf() -> Vec<u8> {
        pdf_page("/MediaBox [0 0 200 100]")
    }

    /// A one-page PDF whose page dictionary also holds `extra`, with a black
    /// 50-point square whose bottom-left corner is at (0, 50).
    fn pdf_page(extra: &str) -> Vec<u8> {
        let stream = "0 g 0 50 50 50 re f";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R {extra} /Contents 4 0 R >>"),
            format!(
                "<< /Length {} >>\nstream\n{stream}\nendstream",
                stream.len()
            ),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    #[test]
    fn renders_the_first_page() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.pdf");
        std::fs::write(&path, tiny_pdf()).unwrap();

        let pdf = Pdf::open(&path).unwrap();
        assert_eq!(pdf.page_count(), 1);
        let image = pdf.render_page(0, 400, 8192).unwrap();
        assert_eq!(image.size, [400, 200]);
        // The square is top left; the rest of the page is white.
        let at = |x: usize, y: usize| image.pixels[y * 400 + x];
        assert_eq!(at(50, 50), egui::Color32::BLACK);
        assert_eq!(at(300, 150), egui::Color32::WHITE);
        assert!(pdf.render_page(1, 400, 8192).is_none());
    }

    fn open(dir: &tempfile::TempDir, bytes: Vec<u8>) -> Pdf {
        let path = dir.path().join("page.pdf");
        std::fs::write(&path, bytes).unwrap();
        Pdf::open(&path).unwrap()
    }

    #[test]
    fn caps_a_tall_page_at_the_texture_limit() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = open(&dir, pdf_page("/MediaBox [0 0 200 4000]"));
        // 800 wide would be 16000 high; capped at 2048 it's 102 wide.
        let image = pdf.render_page(0, 800, 2048).unwrap();
        assert_eq!(image.size, [102, 2048]);
    }

    #[test]
    fn swaps_the_sides_of_a_page_turned_a_quarter() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = open(&dir, pdf_page("/MediaBox [0 0 200 100] /Rotate 90"));
        let image = pdf.render_page(0, 100, 8192).unwrap();
        assert_eq!(image.size, [100, 200]);
        // Turned a quarter clockwise, the square at the page's top left
        // lands at the image's top right.
        let at = |x: usize, y: usize| image.pixels[y * 100 + x];
        assert_eq!(at(75, 25), egui::Color32::BLACK);
        assert_eq!(at(25, 25), egui::Color32::WHITE);
        assert_eq!(at(25, 125), egui::Color32::WHITE);
    }
}
