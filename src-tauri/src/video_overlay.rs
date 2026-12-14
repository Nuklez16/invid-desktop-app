//! Draws screen share tiles over the page on Linux, as Windows does with a
//! child window: decoded frames go from the engine's viewer threads straight
//! to GTK, never through the WebView.
//!
//! The first tile puts the WebKitGTK view in a `gtk::Overlay` with a layer on
//! top that lets every click and key through to the page. The layer draws
//! each tile's latest frame, scaled to fit its place on the page, which the
//! page reports in device pixels (services/voice/nativeShare.ts).
use gtk::{cairo, prelude::*};
use invid_engine::video::{Presenter, Surface};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};
use tauri::WebviewWindow;

pub fn install(window: &WebviewWindow) {
    invid_engine::video::set_presenter(Arc::new(GtkPresenter(window.clone())));
}

struct GtkPresenter(WebviewWindow);
impl GtkPresenter {
    /// Runs `work` on GTK's thread with the layer, building it the first time.
    fn run(&self, work: impl FnOnce(&Layer) + Send + 'static) {
        let _ = self.0.with_webview(move |platform| {
            LAYER.with(|cell| {
                let mut layer = cell.borrow_mut();
                if layer.is_none() {
                    *layer = Layer::build(&platform.inner());
                }
                if let Some(layer) = layer.as_ref() {
                    work(layer)
                }
            })
        });
    }
}
impl Presenter for GtkPresenter {
    fn place(&self, id: u64, rect: Surface) {
        self.run(move |layer| layer.place(id, rect));
    }
    fn show(&self, id: u64, width: u32, height: u32, bgra: Vec<u8>) {
        self.run(move |layer| layer.show(id, width, height, bgra));
    }
    fn close(&self, id: u64) {
        self.run(move |layer| layer.close(id));
    }
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
}

struct Tile {
    rect: Surface,
    image: Option<cairo::ImageSurface>,
}

struct Layer {
    widget: gtk::Fixed,
    tiles: Rc<RefCell<HashMap<u64, Tile>>>,
}
impl Layer {
    fn build(webview: &impl IsA<gtk::Widget>) -> Option<Self> {
        let parent = webview.parent()?.downcast::<gtk::Box>().ok()?;
        let position = parent.children().iter().position(|child| child == webview.upcast_ref())? as i32;
        let overlay = gtk::Overlay::new();
        let focused = webview.has_focus();
        parent.remove(webview);
        overlay.add(webview);
        // A widget without a window of its own: it draws into the overlay's
        // child window, whose input passes through to the page below.
        let widget = gtk::Fixed::new();
        overlay.add_overlay(&widget);
        overlay.set_overlay_pass_through(&widget, true);
        parent.pack_start(&overlay, true, true, 0);
        parent.reorder_child(&overlay, position);
        let tiles: Rc<RefCell<HashMap<u64, Tile>>> = Rc::default();
        let drawn = tiles.clone();
        widget.connect_draw(move |widget, cr| {
            let scale = f64::from(widget.scale_factor().max(1));
            for tile in drawn.borrow().values() {
                let _ = paint(cr, tile, scale);
            }
            gtk::glib::Propagation::Proceed
        });
        overlay.show_all();
        if focused {
            webview.grab_focus();
        }
        Some(Self { widget, tiles })
    }
    fn place(&self, id: u64, rect: Surface) {
        let mut tiles = self.tiles.borrow_mut();
        tiles.entry(id).or_insert(Tile { rect, image: None }).rect = rect;
        self.widget.queue_draw();
    }
    fn show(&self, id: u64, width: u32, height: u32, bgra: Vec<u8>) {
        if !self.tiles.borrow().contains_key(&id) {
            return;
        }
        let image = cairo::ImageSurface::create_for_data(bgra, cairo::Format::ARgb32, width as i32, height as i32, width as i32 * 4).ok();
        if let Some(tile) = self.tiles.borrow_mut().get_mut(&id) {
            tile.image = image;
        }
        self.widget.queue_draw();
    }
    fn close(&self, id: u64) {
        self.tiles.borrow_mut().remove(&id);
        self.widget.queue_draw();
    }
}

/// The tile's place in black, and its frame scaled to fit in the middle.
fn paint(cr: &cairo::Context, tile: &Tile, scale: f64) -> Result<(), cairo::Error> {
    let Surface { x, y, width, height, .. } = tile.rect;
    let (x, y, w, h) = (f64::from(x) / scale, f64::from(y) / scale, f64::from(width) / scale, f64::from(height) / scale);
    cr.save()?;
    cr.rectangle(x, y, w, h);
    cr.clip();
    cr.set_source_rgb(0., 0., 0.);
    cr.paint()?;
    if let Some(image) = &tile.image {
        let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
        let fit = (w / iw).min(h / ih);
        cr.translate(x + (w - iw * fit) / 2., y + (h - ih * fit) / 2.);
        cr.scale(fit, fit);
        cr.set_source_surface(image, 0., 0.)?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint()?;
    }
    cr.restore()
}
