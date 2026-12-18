
pub mod claude;

pub struct HarnessId(&'static str);

impl HarnessId {
    pub const fn new(id: &'static str) -> HarnessId {
        HarnessId(id)
    }
}
