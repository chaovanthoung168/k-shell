use std::io::{self, Write};

/// Monochrome half-block rendering of assets/kshell-logo.png, cropped to the
/// artwork and sampled at 64 pixels wide. Each terminal row holds two pixel rows;
/// spaces preserve the host background without requiring image-protocol support.
pub const LOGO: &str = include_str!("../../assets/welcome-logo.txt");

pub fn write(output: &mut dyn Write, color: bool, width: usize) -> io::Result<()> {
    writeln!(output)?;
    let logo_width = LOGO
        .lines()
        .map(unicode_width::UnicodeWidthStr::width)
        .max()
        .unwrap_or(0);
    if width >= logo_width {
        if color {
            // Keep the host foreground for contrast on both light and dark themes.
            write!(output, "\x1b[1m")?;
        }
        write!(output, "{LOGO}")?;
        if color {
            write!(output, "\x1b[0m")?;
        }
        writeln!(output)?;
    }
    writeln!(output, "Welcome to K Shell")?;
    writeln!(
        output,
        "Type help to begin. Type theme to choose your prompt.\n"
    )?;
    Ok(())
}
