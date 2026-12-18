#[derive(Default)]
pub struct PickerActivity {
    keyboard: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PickerRowState {
    #[default]
    Idle,
    KeyboardActive,
    Disabled,
}

impl PickerRowState {
    pub fn disabled(self, disabled: bool) -> Self {
        if disabled { Self::Disabled } else { self }
    }
}

impl PickerActivity {
    pub fn from_click(&mut self, event: &gpui::ClickEvent) {
        self.keyboard = matches!(event, gpui::ClickEvent::Keyboard(_));
    }

    pub fn navigation(&mut self) {
        self.keyboard = true;
    }

    pub fn pointer(&mut self) -> bool {
        std::mem::replace(&mut self.keyboard, false)
    }

    pub fn lit(&self, active: bool) -> PickerRowState {
        if self.keyboard && active {
            PickerRowState::KeyboardActive
        } else {
            PickerRowState::Idle
        }
    }

    pub fn is_keyboard(&self) -> bool {
        self.keyboard
    }
}
