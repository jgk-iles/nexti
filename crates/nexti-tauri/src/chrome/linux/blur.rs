//! Asks the compositor to blur what's behind the sidebar.
//!
//! On Wayland this uses `ext-background-effect-v1` (KWin 6.7+, and others)
//! or, failing that, KDE's older `org_kde_kwin_blur`, on GTK's own Wayland
//! connection and surface. On X11 it sets `_KDE_NET_WM_BLUR_BEHIND_REGION`,
//! which KWin reads. Elsewhere it does nothing and the page keeps the
//! sidebar opaque.

use gtk::gdk;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor, wl_region, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1 as ext_manager,
    ext_background_effect_surface_v1 as ext_surface,
};
use wayland_protocols_plasma::blur::client::{org_kde_kwin_blur, org_kde_kwin_blur_manager};

/// Tall enough for any screen; the compositor clips the region to the
/// window.
const TALL: i32 = 1 << 15;

/// Blurs the strip `width` CSS pixels wide down the left of the window.
/// Returns the method used, or `None` if the compositor can't blur.
pub fn enable(window: &gtk::ApplicationWindow, width: i32) -> Option<&'static str> {
    let gdk_window = window.window()?;
    let display = gdk_window.display();
    match display.type_().name() {
        "GdkWaylandDisplay" => wayland(&display, &gdk_window, width),
        "GdkX11Display" => x11(&gdk_window, width),
        _ => None,
    }
}

fn x11(window: &gdk::Window, width: i32) -> Option<&'static str> {
    // X11 regions are in device pixels.
    let scale = window.scale_factor().max(1) as libc_ulong;
    let region = [0, 0, width as libc_ulong * scale, TALL as libc_ulong];
    gdk::property_change(
        window,
        &gdk::Atom::intern("_KDE_NET_WM_BLUR_BEHIND_REGION"),
        &gdk::Atom::intern("CARDINAL"),
        32,
        gdk::PropMode::Replace,
        gdk::ChangeData::ULongs(&region),
    );
    Some("_KDE_NET_WM_BLUR_BEHIND_REGION")
}

#[allow(non_camel_case_types)]
type libc_ulong = std::ffi::c_ulong;

/// What has to outlive `enable`: the queue our objects belong to and the
/// effect object itself. Kept for the life of the process.
struct Kept {
    _queue: EventQueue<State>,
    _effect: Box<dyn std::any::Any>,
}

#[derive(Default)]
struct State {
    /// `ext_background_effect_manager_v1.capabilities` said blur works.
    can_blur: bool,
}

fn wayland(display: &gdk::Display, window: &gdk::Window, width: i32) -> Option<&'static str> {
    // SAFETY: both pointers come from GDK's Wayland backend for a realized
    // window (checked by the display type above) and stay valid while the
    // window lives; libwayland lets several users share one display.
    let (conn, surface) = unsafe {
        let wl_display = gdk_wayland_sys::gdk_wayland_display_get_wl_display(
            ToGlibPtr::<*mut gdk::ffi::GdkDisplay>::to_glib_none(display).0 as *mut _,
        );
        let wl_surface = gdk_wayland_sys::gdk_wayland_window_get_wl_surface(
            ToGlibPtr::<*mut gdk::ffi::GdkWindow>::to_glib_none(window).0 as *mut _,
        );
        if wl_display.is_null() || wl_surface.is_null() {
            return None;
        }
        let conn = Connection::from_backend(Backend::from_foreign_display(wl_display as *mut _));
        let id =
            ObjectId::from_ptr(wl_surface::WlSurface::interface(), wl_surface as *mut _).ok()?;
        let surface = wl_surface::WlSurface::from_id(&conn, id).ok()?;
        (conn, surface)
    };

    let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=4, ()).ok()?;
    let region = compositor.create_region(&qh, ());
    region.add(0, 0, width, TALL);

    let mut state = State::default();
    let mut result = None;
    if let Ok(manager) =
        globals.bind::<ext_manager::ExtBackgroundEffectManagerV1, _, _>(&qh, 1..=1, ())
    {
        // The capabilities event arrives right after the bind.
        queue.roundtrip(&mut state).ok()?;
        if state.can_blur {
            let effect = manager.get_background_effect(&surface, &qh, ());
            effect.set_blur_region(Some(&region));
            result = Some((
                Box::new(effect) as Box<dyn std::any::Any>,
                "ext-background-effect-v1",
            ));
        }
    }
    if result.is_none()
        && let Ok(manager) =
            globals.bind::<org_kde_kwin_blur_manager::OrgKdeKwinBlurManager, _, _>(&qh, 1..=1, ())
    {
        let blur = manager.create(&surface, &qh, ());
        blur.set_region(Some(&region));
        blur.commit();
        result = Some((
            Box::new(blur) as Box<dyn std::any::Any>,
            "org_kde_kwin_blur",
        ));
    }
    region.destroy();
    let (effect, method) = result?;
    conn.flush().ok()?;
    // The state applies on the surface's next commit, which GTK makes on
    // its next frame.
    std::mem::forget(Kept {
        _queue: queue,
        _effect: effect,
    });
    Some(method)
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_manager::ExtBackgroundEffectManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_manager::ExtBackgroundEffectManagerV1,
        event: ext_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_manager::Event::Capabilities { flags } = event {
            state.can_blur = flags
                .into_result()
                .is_ok_and(|f| f.contains(ext_manager::Capability::Blur));
        }
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore ext_surface::ExtBackgroundEffectSurfaceV1);
delegate_noop!(State: ignore org_kde_kwin_blur_manager::OrgKdeKwinBlurManager);
delegate_noop!(State: ignore org_kde_kwin_blur::OrgKdeKwinBlur);
