//! Pack retained texture rectangles without allocating an image for each patch.
use std::io;

const MAX_SIDE: usize = 8192;

pub(super) struct Packing<const N: usize> {
    pub offsets: [[usize; 2]; N],
    pub size: [usize; 2],
}

pub(super) fn pack<const N: usize>(sizes: [[usize; 2]; N]) -> io::Result<Packing<N>> {
    let rows = pack_rows(sizes);
    let columns = pack_rows(sizes.map(|[w, h]| [h, w])).map(|packing| Packing {
        offsets: packing.offsets.map(|[x, y]| [y, x]),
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

fn pack_rows<const N: usize>(sizes: [[usize; 2]; N]) -> Option<Packing<N>> {
    let mut order: [usize; N] = std::array::from_fn(|i| i);
    order.sort_unstable_by_key(|&i| (std::cmp::Reverse(sizes[i][1]), i));
    let widest = sizes.iter().map(|s| s[0]).max().unwrap_or(0);
    // A wider shelf can leave less empty area between the actual rectangles.
    (widest..=MAX_SIDE)
        .step_by(256)
        .chain([MAX_SIDE])
        .filter(|&width| width >= widest)
        .filter_map(|width| shelves(&sizes, &order, width))
        .min_by_key(|layout| layout.size[0] * layout.size[1])
}

fn shelves<const N: usize>(
    sizes: &[[usize; 2]; N],
    order: &[usize; N],
    limit: usize,
) -> Option<Packing<N>> {
    // A shelf stores used width and its top y. Heights are in descending order.
    let mut shelves: Vec<[usize; 2]> = Vec::new();
    let mut offsets = [[0, 0]; N];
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
