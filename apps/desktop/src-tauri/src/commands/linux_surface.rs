//! Superficie de vídeo en Linux (X11, y Wayland a través de XWayland).
//!
//! En macOS y Windows la ventana de mpv queda DEBAJO del webview transparente y el
//! DOM se pinta encima del vídeo. X11 no tiene equivalente con ventanas hijas: una
//! hija siempre se pinta sobre su padre, el servidor X nunca mezcla hermanas con
//! alfa y un compositor solo mezcla ventanas de primer nivel. Incrustar mpv con
//! `wid=<ventana de Tauri>` (lo que hace tauri-plugin-libmpv por defecto) deja el
//! vídeo encima de todo el webview, controles incluidos.
//!
//! Lo que hacemos es lo mismo que las «composited child windows» de GTK 2:
//!
//! 1. Creamos una ventana X hija de la ventana de Tauri (el *contenedor*) y su XID
//!    va a mpv como `wid`. mpv crea su propia ventana dentro y renderiza con su VO
//!    normal (`gpu-next`): para mpv no cambia nada.
//! 2. El contenedor se redirige FUERA DE PANTALLA con XComposite (`RedirectManual`):
//!    el servidor deja de pintarlo y guarda su contenido, ventana de mpv incluida,
//!    en un pixmap. Una hija redirigida tampoco recorta a su padre.
//! 3. XDamage avisa cuando mpv presenta un fotograma y el `draw` de la ventana GTK
//!    pinta ese pixmap en el rectángulo de `.video-area` por DEBAJO de lo que ya
//!    dibujó el webview (ver `Surface::paint`). Todo ocurre dentro del proceso, así
//!    que no hace falta compositor (funciona en un Xvfb pelado).
//! 4. El contenedor tiene la región de entrada vacía: el ratón sobre el vídeo llega
//!    al webview, como en las otras plataformas.
//!
//! La copia del pixmap al back buffer de GTK es una composición XRender que hace el
//! servidor X; no se lee nada de vuelta a la CPU.
//!
//! Todo se ejecuta en el hilo principal de GTK: la conexión X de GDK no es segura
//! entre hilos, y el estado vive en un `thread_local`.

use std::cell::RefCell;
use std::ffi::{c_int, c_uint, c_ulong, c_void};

use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use tauri::Manager;
use x11::xlib;

// Los crates de X11 que hay en el árbol no cubren Composite, Damage ni Shape;
// declaramos solo las cinco funciones que usamos. Las tres bibliotecas son
// dependencias de GTK 3 en cualquier distribución, así que siempre están.
#[link(name = "Xcomposite")]
extern "C" {
    fn XCompositeQueryExtension(dpy: *mut xlib::Display, event_base: *mut c_int, error_base: *mut c_int) -> c_int;
    fn XCompositeRedirectWindow(dpy: *mut xlib::Display, window: xlib::Window, update: c_int);
    fn XCompositeNameWindowPixmap(dpy: *mut xlib::Display, window: xlib::Window) -> xlib::Pixmap;
}

#[link(name = "Xdamage")]
extern "C" {
    fn XDamageQueryExtension(dpy: *mut xlib::Display, event_base: *mut c_int, error_base: *mut c_int) -> c_int;
    fn XDamageCreate(dpy: *mut xlib::Display, drawable: xlib::Drawable, level: c_int) -> c_ulong;
    fn XDamageSubtract(dpy: *mut xlib::Display, damage: c_ulong, repair: c_ulong, parts: c_ulong);
}

#[link(name = "Xext")]
extern "C" {
    fn XShapeCombineRectangles(
        dpy: *mut xlib::Display,
        dest: xlib::Window,
        dest_kind: c_int,
        x_off: c_int,
        y_off: c_int,
        rectangles: *mut xlib::XRectangle,
        n_rects: c_int,
        op: c_int,
        ordering: c_int,
    );
}

#[link(name = "cairo")]
extern "C" {
    fn cairo_xlib_surface_create(
        dpy: *mut xlib::Display,
        drawable: xlib::Drawable,
        visual: *mut xlib::Visual,
        width: c_int,
        height: c_int,
    ) -> *mut gtk::cairo::ffi::cairo_surface_t;
}

const COMPOSITE_REDIRECT_MANUAL: c_int = 1;
const X_DAMAGE_REPORT_NON_EMPTY: c_int = 3;
const X_DAMAGE_NOTIFY: c_int = 0;
const SHAPE_SET: c_int = 0;
const SHAPE_INPUT: c_int = 2;
const UNSORTED: c_int = 0;

/// Área de vídeo en píxeles lógicos (CSS) de la ventana.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

struct Surface {
    window: gtk::ApplicationWindow,
    display: *mut xlib::Display,
    visual: *mut xlib::Visual,
    container: xlib::Window,
    damage: c_ulong,
    damage_event: c_int,
    /// Tamaño del contenedor en píxeles de dispositivo.
    size: (u32, u32),
    /// Pixmap fuera de pantalla del contenedor y la superficie cairo sobre él. Cada
    /// redimensionado los invalida: X reserva un pixmap nuevo para el nuevo tamaño.
    pixmap: Option<(xlib::Pixmap, gtk::cairo::Surface)>,
    /// Copia ARGB del fotograma, reutilizada mientras no cambie el tamaño (ver `paint`).
    argb: Option<gtk::cairo::Surface>,
    rect: Option<Rect>,
    visible: bool,
}

thread_local! {
    static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
}

/// Crea el contenedor (una sola vez) y devuelve su XID para el `wid` de mpv.
pub fn create(app: &tauri::AppHandle) -> Result<i64, String> {
    if let Some(xid) = SURFACE.with(|s| s.borrow().as_ref().map(|s| s.container)) {
        return Ok(xid as i64);
    }

    let window = app
        .get_webview_window("main")
        .ok_or("Could not find main window")?
        .gtk_window()
        .map_err(|e| format!("Could not get the GTK window: {e}"))?;
    let gdk_window = window.window().ok_or("The main window is not realized")?;
    let gdk_display = gdk_window.display();
    let x11_display = gdk_display
        .downcast_ref::<gdkx11::X11Display>()
        .ok_or("The display is not X11 (GDK_BACKEND must be x11)")?;
    let x11_window = gdk_window
        .downcast_ref::<gdkx11::X11Window>()
        .ok_or("The main window is not an X11 window")?;
    let toplevel = x11_window.xid();

    let display = unsafe { gdkx11::ffi::gdk_x11_display_get_xdisplay(x11_display.to_glib_none().0) }
        as *mut xlib::Display;

    let (mut ev, mut err) = (0, 0);
    if unsafe { XCompositeQueryExtension(display, &mut ev, &mut err) } == 0 {
        return Err("The X server has no Composite extension".into());
    }
    let mut damage_event = 0;
    if unsafe { XDamageQueryExtension(display, &mut damage_event, &mut err) } == 0 {
        return Err("The X server has no Damage extension".into());
    }

    x11_display.error_trap_push();
    let (container, visual, damage) = unsafe {
        let screen = xlib::XDefaultScreen(display);
        let visual = xlib::XDefaultVisual(display, screen);
        let depth = xlib::XDefaultDepth(display, screen);
        // Visual y colormap explícitos: la ventana de Tauri es ARGB (transparent:
        // true) y un hijo con otro visual exige colormap y border_pixel propios o
        // el servidor responde BadMatch. Con el visual por defecto (24 bits), el
        // pixmap que pintamos luego es opaco, que es lo que queremos.
        let mut attrs: xlib::XSetWindowAttributes = std::mem::zeroed();
        attrs.colormap = xlib::XCreateColormap(display, toplevel, visual, xlib::AllocNone);
        attrs.border_pixel = 0;
        attrs.background_pixel = xlib::XBlackPixel(display, screen);
        let container = xlib::XCreateWindow(
            display,
            toplevel,
            0,
            0,
            1,
            1,
            0,
            depth,
            xlib::InputOutput as c_uint,
            visual,
            xlib::CWColormap | xlib::CWBorderPixel | xlib::CWBackPixel,
            &mut attrs,
        );
        // Región de entrada vacía: los clics y el movimiento sobre el vídeo tienen
        // que llegar al webview, no a la ventana de mpv. La región de entrada de un
        // padre recorta la de sus hijos, así que también cubre la que crea mpv.
        XShapeCombineRectangles(display, container, SHAPE_INPUT, 0, 0, std::ptr::null_mut(), 0, SHAPE_SET, UNSORTED);
        XCompositeRedirectWindow(display, container, COMPOSITE_REDIRECT_MANUAL);
        xlib::XLowerWindow(display, container);
        xlib::XMapWindow(display, container);
        let damage = XDamageCreate(display, container, X_DAMAGE_REPORT_NON_EMPTY);
        xlib::XFlush(display);
        (container, visual, damage)
    };
    let x_error = x11_display.error_trap_pop();
    if x_error != 0 || container == 0 {
        return Err(format!("Could not create the video container window (X error {x_error})"));
    }

    // Se pinta DESPUÉS de los hijos (`after`), no antes: WebKitGTK copia su capa
    // con OPERATOR_SOURCE, así que todo lo pintado debajo queda sustituido por sus
    // píxeles transparentes. Por eso el vídeo entra con DEST_OVER (ver `paint`).
    window.connect_local("draw", true, |args| {
        if let Some(cr) = args.get(1).and_then(|v| v.get::<gtk::cairo::Context>().ok()) {
            SURFACE.with(|s| {
                if let Some(surface) = s.borrow_mut().as_mut() {
                    surface.paint(&cr);
                }
            });
        }
        Some(false.to_value())
    });

    unsafe {
        gtk::gdk::ffi::gdk_window_add_filter(std::ptr::null_mut(), Some(damage_filter), std::ptr::null_mut());
    }

    SURFACE.with(|s| {
        *s.borrow_mut() = Some(Surface {
            window,
            display,
            visual,
            container,
            damage,
            damage_event,
            size: (1, 1),
            pixmap: None,
            argb: None,
            rect: None,
            visible: false,
        })
    });
    log::info!("[player] Linux video surface created: container=0x{container:x} parent=0x{toplevel:x}");
    Ok(container as i64)
}

/// Coloca el vídeo bajo el rect de `.video-area` (px CSS, viewport del webview) y lo muestra.
pub fn resize(x: f64, y: f64, width: f64, height: f64) -> Result<(), String> {
    SURFACE.with(|s| {
        let mut guard = s.borrow_mut();
        let surface = guard.as_mut().ok_or("mpv video surface not created")?;
        surface.set_rect(Rect { x, y, width, height });
        Ok(())
    })
}

pub fn hide() {
    SURFACE.with(|s| {
        if let Some(surface) = s.borrow_mut().as_mut() {
            if surface.visible {
                surface.visible = false;
                surface.queue_redraw();
            }
        }
    });
}

impl Surface {
    fn set_rect(&mut self, css: Rect) {
        // El rect llega relativo al viewport del webview; el webview vive dentro
        // del vbox de tao, que puede no empezar en (0,0) si hay barra de menú.
        let (dx, dy) = self
            .window
            .child()
            .and_then(|child| child.translate_coordinates(&self.window, 0, 0))
            .unwrap_or((0, 0));
        // Ajuste hacia fuera a píxeles enteros, como en macOS: una franja
        // fraccionaria sin vídeo debajo se vería a través del agujero del DOM.
        let left = css.x.floor();
        let top = css.y.floor();
        let rect = Rect {
            x: left + dx as f64,
            y: top + dy as f64,
            width: ((css.x + css.width).ceil() - left).max(1.0),
            height: ((css.y + css.height).ceil() - top).max(1.0),
        };

        let scale = self.window.scale_factor().max(1) as f64;
        let size = (
            (rect.width * scale).round().max(1.0) as u32,
            (rect.height * scale).round().max(1.0) as u32,
        );
        if size != self.size {
            self.release_pixmap();
            unsafe {
                // mpv sigue el tamaño de la ventana que recibe en `wid`.
                xlib::XResizeWindow(self.display, self.container, size.0, size.1);
                xlib::XFlush(self.display);
            }
            self.size = size;
        }

        let old = self.rect.replace(rect);
        let was_visible = std::mem::replace(&mut self.visible, true);
        if let (Some(old), true) = (old, was_visible) {
            if old != rect {
                self.queue_area(old);
            }
        }
        self.queue_redraw();
    }

    fn paint(&mut self, cr: &gtk::cairo::Context) {
        let Some(rect) = self.rect.filter(|_| self.visible) else {
            return;
        };
        let scale = self.window.scale_factor().max(1) as f64;
        if self.ensure_pixmap(scale).is_none() {
            return;
        }
        // Intermedia ARGB del tamaño del contenedor (píxeles de dispositivo; hereda
        // la escala del destino). Se crea una vez por tamaño: un `push_group` por
        // fotograma reservaba un pixmap nuevo en el servidor X cada vez.
        if self.argb.is_none() {
            self.argb = cr
                .target()
                .create_similar(gtk::cairo::Content::ColorAlpha, self.size.0 as i32, self.size.1 as i32)
                .ok();
        }
        let (Some((_, source)), Some(argb)) = (self.pixmap.as_ref(), self.argb.as_ref()) else {
            return;
        };
        let _ = cr.save();
        // DEST_OVER compone por DEBAJO de lo que ya hay: donde el webview dejó alfa
        // 0 (el agujero de `.video-area`) aparece el vídeo, donde es opaco no cambia
        // nada, y los degradados semitransparentes de los controles se mezclan con
        // la imagen, igual que en macOS y Windows. El vídeo pasa antes por la
        // intermedia ARGB: con el pixmap xlib (24 bits) directamente como fuente,
        // cairo no pinta nada con DEST_OVER (medido en Xvfb); con OVER sí.
        if let Ok(copy) = gtk::cairo::Context::new(argb) {
            copy.set_operator(gtk::cairo::Operator::Source);
            if copy.set_source_surface(source, 0.0, 0.0).is_ok() {
                let _ = copy.paint();
            }
        }
        cr.set_operator(gtk::cairo::Operator::DestOver);
        if cr.set_source_surface(argb, rect.x, rect.y).is_ok() {
            cr.rectangle(rect.x, rect.y, rect.width, rect.height);
            let _ = cr.fill();
        }
        // Negro debajo de todo lo demás: sin compositor, un píxel transparente de
        // una ventana ARGB se ve como basura, y con compositor dejaría ver el
        // escritorio, que es justo lo que macOS se esfuerza en evitar.
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();
        let _ = cr.restore();
    }

    fn ensure_pixmap(&mut self, scale: f64) -> Option<&gtk::cairo::Surface> {
        if self.pixmap.is_none() {
            let display = self.gdk_x11_display()?;
            display.error_trap_push();
            let pixmap = unsafe { XCompositeNameWindowPixmap(self.display, self.container) };
            unsafe { xlib::XSync(self.display, xlib::False) };
            if display.error_trap_pop() != 0 || pixmap == 0 {
                // El contenedor aún no es visible (ventana sin mapear): se reintenta
                // en el siguiente draw.
                return None;
            }
            let raw = unsafe {
                cairo_xlib_surface_create(
                    self.display,
                    pixmap,
                    self.visual,
                    self.size.0 as c_int,
                    self.size.1 as c_int,
                )
            };
            let surface = unsafe { gtk::cairo::Surface::from_raw_full(raw) }.ok()?;
            surface.set_device_scale(scale, scale);
            self.pixmap = Some((pixmap, surface));
        }
        self.pixmap.as_ref().map(|(_, surface)| surface)
    }

    fn release_pixmap(&mut self) {
        self.argb = None;
        if let Some((pixmap, surface)) = self.pixmap.take() {
            surface.finish();
            unsafe { xlib::XFreePixmap(self.display, pixmap) };
        }
    }

    fn gdk_x11_display(&self) -> Option<gdkx11::X11Display> {
        self.window.display().downcast::<gdkx11::X11Display>().ok()
    }

    fn queue_redraw(&self) {
        // Se repinta la ventana entera y no solo el rect: el fondo negro de
        // `paint` cubre toda la ventana y debe aparecer o desaparecer con el vídeo.
        self.window.queue_draw();
    }

    fn queue_area(&self, rect: Rect) {
        self.window.queue_draw_area(
            rect.x.floor() as i32,
            rect.y.floor() as i32,
            rect.width.ceil() as i32,
            rect.height.ceil() as i32,
        );
    }
}

/// Filtro GDK para los eventos de XDamage, que GDK no conoce.
unsafe extern "C" fn damage_filter(
    xevent: *mut gtk::gdk::ffi::GdkXEvent,
    _event: *mut gtk::gdk::ffi::GdkEvent,
    _data: *mut c_void,
) -> gtk::gdk::ffi::GdkFilterReturn {
    let event = &*(xevent as *const xlib::XEvent);
    let handled = SURFACE.with(|s| {
        let Ok(guard) = s.try_borrow() else {
            return false;
        };
        let Some(surface) = guard.as_ref() else {
            return false;
        };
        if event.get_type() != surface.damage_event + X_DAMAGE_NOTIFY {
            return false;
        }
        // ReportNonEmpty: no llega otro aviso hasta vaciar el daño acumulado.
        XDamageSubtract(surface.display, surface.damage, 0, 0);
        if let (true, Some(rect)) = (surface.visible, surface.rect) {
            surface.queue_area(rect);
        }
        true
    });
    if handled {
        gtk::gdk::ffi::GDK_FILTER_REMOVE
    } else {
        gtk::gdk::ffi::GDK_FILTER_CONTINUE
    }
}
