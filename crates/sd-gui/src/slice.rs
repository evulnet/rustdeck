//! Slicing one picture across a block of keys: which keys, and the profile
//! edit. The crop math is `sd_render::slice_crop`; this only places it.

use sd_proto::{AssetId, Color, Content, Crop, Fit, Profile, Tile};

/// A rectangle of keys on a deck `deck_cols` wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub row: u8,
    pub col: u8,
    pub rows: u8,
    pub cols: u8,
}

impl Block {
    /// The block with keys `a` and `b` at opposite corners.
    pub fn spanning(a: u8, b: u8, deck_cols: u8) -> Block {
        let dc = deck_cols.max(1);
        let (ra, ca) = (a / dc, a % dc);
        let (rb, cb) = (b / dc, b % dc);
        Block {
            row: ra.min(rb),
            col: ca.min(cb),
            rows: ra.abs_diff(rb) + 1,
            cols: ca.abs_diff(cb) + 1,
        }
    }

    /// Its keys, row by row (the order `slice_crop` gives the crops in).
    pub fn keys(&self, deck_cols: u8) -> Vec<u8> {
        (self.row..self.row + self.rows)
            .flat_map(|r| (self.col..self.col + self.cols).map(move |c| r * deck_cols + c))
            .collect()
    }

    pub fn contains(&self, key: u8, deck_cols: u8) -> bool {
        let dc = deck_cols.max(1);
        let (r, c) = (key / dc, key % dc);
        (self.row..self.row + self.rows).contains(&r)
            && (self.col..self.col + self.cols).contains(&c)
    }
}

/// Which of `keys` already have something on them.
pub fn occupied(profile: &Profile, keys: &[u8]) -> Vec<u8> {
    keys.iter()
        .copied()
        .filter(|k| profile.tile(*k).is_some())
        .collect()
}

/// `profile` with each key showing its slice of `image`. A key that had
/// something keeps what pressing it does (actions, long press, toggle,
/// cooldown, press feedback); its picture and label are replaced.
pub fn apply(profile: &Profile, keys: &[u8], image: &AssetId, crops: &[Crop]) -> Profile {
    let mut p = profile.clone();
    for (&key, &crop) in keys.iter().zip(crops) {
        let mut t = p.tile(key).cloned().unwrap_or_else(|| Tile::visual(key));
        t.content = Content::Visual {
            image: Some(image.clone()),
            fit: Fit::Cover,
            bg: Color::BLACK,
            crop: Some(crop),
            tint: None,
        };
        t.label = None;
        p.set_tile(t);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use sd_proto::{Action, ProfileName};

    #[test]
    fn a_block_spans_two_corners_either_way() {
        // A 5-wide deck: key 1 is (0,1), key 13 is (2,3).
        let b = Block::spanning(13, 1, 5);
        assert_eq!(
            b,
            Block {
                row: 0,
                col: 1,
                rows: 3,
                cols: 3
            }
        );
        assert_eq!(b.keys(5), vec![1, 2, 3, 6, 7, 8, 11, 12, 13]);
        assert_eq!(
            Block::spanning(3, 11, 5).keys(5),
            vec![1, 2, 3, 6, 7, 8, 11, 12, 13]
        );
        assert!(b.contains(7, 5) && !b.contains(0, 5) && !b.contains(4, 5));
        assert_eq!(Block::spanning(4, 4, 5).keys(5), vec![4]);
    }

    #[test]
    fn applying_replaces_pictures_and_keeps_actions() {
        let mut p = Profile::new(ProfileName::new("p").unwrap());
        let mut t = Tile::visual(1);
        t.action = Some(Action::Back);
        t.label = Some(sd_proto::Label {
            text: "old".into(),
            size: 14.0,
            color: Color::WHITE,
            position: Default::default(),
        });
        p.set_tile(t);
        let asset = AssetId::new(format!("{}.png", "a".repeat(64))).unwrap();
        let crops = sd_render::slice_crop(Crop::FULL, 2, 1, 0.0);
        assert_eq!(occupied(&p, &[0, 1]), vec![1]);
        let out = apply(&p, &[0, 1], &asset, &crops);
        for (k, c) in [(0u8, crops[0]), (1, crops[1])] {
            let t = out.tile(k).unwrap();
            assert_eq!(
                t.content,
                Content::Visual {
                    image: Some(asset.clone()),
                    fit: Fit::Cover,
                    bg: Color::BLACK,
                    crop: Some(c),
                    tint: None,
                }
            );
            assert!(t.label.is_none());
        }
        assert_eq!(out.tile(1).unwrap().action, Some(Action::Back));
        out.validate(15).unwrap();
    }
}
