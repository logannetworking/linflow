// SPDX-License-Identifier: GPL-3.0-or-later
//! Compile the Slint UI into Rust at build time.

fn main() {
    // "fluent" rather than the native Qt style: it lets the app switch light/dark itself.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    if let Err(e) = slint_build::compile_with_config("ui/main.slint", config) {
        // A build script reports failure by panicking; there is no caller to return to.
        #[allow(clippy::panic)]
        {
            panic!("compiling ui/main.slint: {e}");
        }
    }
}
