use crate::protocol::{
    ids::{data as D, entity_type},
    packets::{self as pk, Data},
    Pkt, Text,
};

pub struct Display {
    pub id: i32,
    pos: (f64, f64, f64),
}
const BRIGHT: i32 = (15 << 4) | (15 << 20);
impl Display {
    pub const fn new(id: i32, pos: (f64, f64, f64)) -> Self {
        Self { id, pos }
    }
    fn spawn(&self, kind: i32, data: &[(u8, Data)]) -> [Pkt; 2] {
        let id = self.id;
        let uuid = 0x5bec7a70_0000_4000_8000_000000000000 | (id as u32 as u128) << 16;
        let (x, y, z) = self.pos;
        [pk::add_entity(id, uuid, kind, x, y, z, 0.0, 0.0), pk::entity_data(id, data)]
    }
    pub fn text(&self, text: Text, scale: f32) -> [Pkt; 2] {
        self.spawn(
            entity_type::TEXT_DISPLAY,
            &[
                (D::TEXT, Data::Text(text)),
                (D::BILLBOARD, Data::Byte(3)),
                (D::SCALE, Data::Vec3(scale, scale, scale)),
                (D::BACKGROUND, Data::Int(0)),
                (D::STYLE_FLAGS, Data::Byte(1)),
                (D::BRIGHTNESS, Data::Int(BRIGHT)),
                (D::VIEW_RANGE, Data::Float(2.0)),
            ],
        )
    }
    pub fn item(&self, item: i32, scale: f32) -> [Pkt; 2] {
        self.spawn(
            entity_type::ITEM_DISPLAY,
            &[
                (D::ITEM_STACK, Data::Item(pk::item_stack(item, 1))),
                (D::ITEM_DISPLAY_CONTEXT, Data::Byte(8)),
                (D::SCALE, Data::Vec3(scale, scale, scale)),
                (D::BRIGHTNESS, Data::Int(BRIGHT)),
            ],
        )
    }
    pub fn caption(&self, text: Text) -> Pkt {
        pk::entity_data(self.id, &[(D::TEXT, Data::Text(text))])
    }
    pub fn animate(&self, ticks: i32, yaw: f32, height: f32) -> Pkt {
        pk::entity_data(
            self.id,
            &[
                (D::INTERP_START, Data::Int(0)),
                (D::INTERP_DURATION, Data::Int(ticks)),
                (D::LEFT_ROTATION, Data::Quat(0.0, (yaw / 2.0).sin(), 0.0, (yaw / 2.0).cos())),
                (D::TRANSLATION, Data::Vec3(0.0, height, 0.0)),
            ],
        )
    }
}
