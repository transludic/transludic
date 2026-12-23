/// A level's text, width and style are constant. ColoredString decides
/// whether to emit ANSI escapes each time it is displayed, so a change
/// to the terminal color override still takes effect immediately.
#[cfg(not(target_family = "wasm"))]
fn label(level: log::Level) -> &'static colored::ColoredString {
    use colored::{ColoredString, Colorize};
    use log::Level::*;
    use std::sync::LazyLock;

    static LABELS: LazyLock<[ColoredString; 5]> = LazyLock::new(|| {
        [
            format!("{Error:<5}").red(),
            format!("{Warn:<5}").yellow(),
            format!("{Info:<5}").cyan(),
            format!("{Debug:<5}").purple(),
            format!("{Trace:<5}").normal(),
        ]
    });
    &LABELS[level as usize - 1]
}

struct Logger {}
impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // naga (the native WebGPU player's shader translator) logs every expression it
        // resolves at debug level: only its warnings and errors.
        // The same for the JIT spike's wasmtime and Cranelift (each compile logs its passes).
        let t = metadata.target();
        !((t.starts_with("naga") || t.starts_with("cranelift") || t.starts_with("wasmtime"))
            && metadata.level() > log::Level::Warn)
    }

    #[cfg(not(target_family = "wasm"))]
    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = label(record.level());
        println!(
            "{} {}:{} {}",
            level,
            record.file().unwrap_or("?"),
            record.line().unwrap_or(0),
            record.args()
        );
    }

    #[cfg(target_family = "wasm")]
    fn log(&self, record: &log::Record) {
        let s: wasm_bindgen::JsValue = format!(
            "{}:{} {}",
            record.file().unwrap_or("?"),
            record.line().unwrap_or(0),
            record.args()
        )
        .into();
        match record.level() {
            log::Level::Error => web_sys::console::error_1(&s),
            log::Level::Warn => web_sys::console::warn_1(&s),
            log::Level::Info => web_sys::console::log_1(&s),
            log::Level::Debug | log::Level::Trace => web_sys::console::debug_1(&s),
        }
    }

    fn flush(&self) {}
}

static LOGGER: Logger = Logger {};

pub fn init() {
    log::set_logger(&LOGGER).unwrap();
    log::set_max_level(log::LevelFilter::Debug);
}

#[test]
#[cfg(not(target_family = "wasm"))]
fn cached_labels_follow_color_override() {
    use colored::{Colorize, control};
    use log::Level::*;

    for enable in [false, true, false] {
        control::set_override(enable);
        for level in [Error, Warn, Info, Debug, Trace] {
            let text = format!("{level:<5}");
            let expected = match level {
                Error => text.red(),
                Warn => text.yellow(),
                Info => text.cyan(),
                Debug => text.purple(),
                Trace => text.normal(),
            };
            assert_eq!(expected.to_string(), label(level).to_string());
        }
    }
    control::unset_override();
}
