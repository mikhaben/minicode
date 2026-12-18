use std::rc::Rc;

use minicode_platform::date::SystemDateText;

pub fn system_dates() -> Rc<SystemDateText> {
    thread_local! {
        static DATES: Rc<SystemDateText> = Rc::new(SystemDateText::new(None));
    }
    DATES.with(Rc::clone)
}
