//! Pictures of the options that give the surroundings a size.

use openvrx_brand::color::Mode;
use openvrx_brand::look::Look;
use openvrx_config::DomeConfig;
use openvrx_room_setup::RoomSetup;

use super::*;

/// Both groups of Personalize that have them, found by a search: the scene of
/// the VR View with a size and the headset's own without, and the other way
/// round where nobody has set up the room.
#[test]
#[ignore = "only makes pictures"]
fn dome_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| {
        ctx.state.personalize.search("camera height");
        crate::pages::personalize::show(ui, ctx);
    };
    let usual = DomeConfig::default();
    let scaled = DomeConfig { enabled: true, size: 14.0, ..usual };
    for (name, mode, here, headset) in [("here", Mode::Light, scaled, usual), ("headset", Mode::Dark, usual, scaled)] {
        let mut prefs = Prefs::default();
        prefs.set_look(Look { mode, ..Look::default() });
        (prefs.environment.dome, prefs.headset_environment.follow) = (here, false);
        let mut config = openvrx_config::RuntimeConfig::default();
        config.environment.dome = headset;
        let mut model = Model::default();
        (model.conn, model.config) = (Conn::Connected, Some(config));
        model.room = Some(RoomSetup { floor_height: here.enabled.then_some(0.0), ..RoomSetup::default() });
        picture(&gpu, &mut prefs, &model, Of::Tall(show), &folder.join(format!("pc-personalize-scaled-{name}.png")));
    }
}
