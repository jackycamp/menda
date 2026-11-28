//! Pack retained texture rectangles without allocating an image for each patch.
use std::io;

const MAX_SIDE: usize = 8192;

pub(super) struct Packing {
    pub offsets: Vec<[usize; 2]>,
    pub size: [usize; 2],
}

pub(super) fn pack(sizes: &[[usize; 2]]) -> io::Result<Packing> {
    let rows = pack_rows(sizes);
    let flipped: Vec<_> = sizes.iter().map(|&[w, h]| [h, w]).collect();
    let columns = pack_rows(&flipped).map(|packing| Packing {
        offsets: packing.offsets.into_iter().map(|[x, y]| [y, x]).collect(),
        size: [packing.size[1], packing.size[0]],
    });
    rows.into_iter()
        .chain(columns)
        .min_by_key(|layout| layout.size[0] * layout.size[1])
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Kitty texture exceeds atlas dimensions",
            )
        })
}

fn pack_rows(sizes: &[[usize; 2]]) -> Option<Packing> {
    let mut order: Vec<_> = (0..sizes.len()).collect();
    order.sort_unstable_by_key(|&i| (std::cmp::Reverse(sizes[i][1]), i));
    let widest = sizes.iter().map(|s| s[0]).max().unwrap_or(0);
    // A wider shelf can leave less empty area between the actual rectangles.
    (widest..=MAX_SIDE)
        .step_by(256)
        .chain([MAX_SIDE])
        .filter(|&width| width >= widest)
        .filter_map(|width| shelves(sizes, &order, width))
        .min_by_key(|layout| layout.size[0] * layout.size[1])
}

fn shelves(sizes: &[[usize; 2]], order: &[usize], limit: usize) -> Option<Packing> {
    // A shelf stores used width and its top y. Heights are in descending order.
    let mut shelves: Vec<[usize; 2]> = Vec::new();
    let mut offsets = vec![[0, 0]; sizes.len()];
    let mut height = 0;
    for &i in order {
        let [w, h] = sizes[i];
        if let Some([used, y]) = shelves.iter_mut().find(|[used, _]| *used + w <= limit) {
            offsets[i] = [*used, *y];
            *used += w;
        } else {
            offsets[i] = [0, height];
            shelves.push([w, height]);
            height += h;
            if height > MAX_SIDE {
                return None;
            }
        }
    }
    let width = shelves.iter().map(|s| s[0]).max().unwrap_or(0);
    Some(Packing {
        offsets,
        size: [width, height],
    })
}
