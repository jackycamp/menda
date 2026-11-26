use super::atlas::Camera;

#[derive(Default)]
pub(super) struct Input {
    pub camera: Camera,
    pub foreground: Option<[u8; 3]>,
    pub quit: bool,
}

impl vte::Perform for Input {
    fn print(&mut self, key: char) {
        match key {
            'q' => self.quit = true,
            '+' | '=' => self.camera.zoom = (self.camera.zoom + 1).min(28),
            '-' => self.camera.zoom = (self.camera.zoom - 1).max(-12),
            'h' => self.camera.pan(-1.0, 0.0),
            'l' => self.camera.pan(1.0, 0.0),
            'j' => self.camera.pan(0.0, 1.0),
            'k' => self.camera.pan(0.0, -1.0),
            _ => {}
        }
    }

    fn execute(&mut self, byte: u8) {
        self.quit |= byte == 3;
    }

    fn csi_dispatch(&mut self, _: &vte::Params, _: &[u8], ignore: bool, key: char) {
        if !ignore {
            match key {
                'A' => self.print('k'),
                'B' => self.print('j'),
                'C' => self.print('l'),
                'D' => self.print('h'),
                _ => {}
            }
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _: bool) {
        if let [b"10", value] = params
            && let Some(rgb) = parse_rgb(value)
        {
            self.foreground = Some(rgb);
        }
    }
}

fn parse_rgb(value: &[u8]) -> Option<[u8; 3]> {
    let rgb = std::str::from_utf8(value).ok()?.strip_prefix("rgb:")?;
    let mut parts = rgb.split('/');
    let mut color = [0; 3];
    for channel in &mut color {
        let part = parts.next()?;
        if !(1..=4).contains(&part.len()) || !part.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(part, 16).ok()?;
        let max = (1 << (4 * part.len())) - 1;
        *channel = ((255 * value + max / 2) / max) as u8;
    }
    parts.next().is_none().then_some(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_reply_and_keys_can_share_or_split_reads() {
        let mut parser = vte::Parser::<64>::new_with_size();
        let mut input = Input::default();
        parser.advance(&mut input, b"+\x1b]10;rgb:f/");
        parser.advance(&mut input, b"80/0000\x1b\\\x1b[D");
        assert_eq!(input.foreground, Some([255, 128, 0]));
        assert_eq!(input.camera.zoom, 1);
        assert!(input.camera.x < 0.0);
        parser.advance(&mut input, b"\x1b]10;qqqq\x07");
        assert!(!input.quit);
    }
}
