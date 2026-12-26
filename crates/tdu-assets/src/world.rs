use std::path::PathBuf;

pub const HAWAII_AREA_COLUMNS: u8 = 11;
pub const HAWAII_AREA_ROWS: u8 = 9;
pub const HAWAII_SECTOR_COLUMNS: u8 = 8;
pub const HAWAII_SECTOR_ROWS: u8 = 8;
pub const HAWAII_SECTOR_SIZE: i32 = 768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HawaiiAreaCell {
    pub x: u8,
    pub y: u8,
}

impl HawaiiAreaCell {
    pub fn new(x: u8, y: u8) -> Option<Self> {
        (x < HAWAII_AREA_COLUMNS && y < HAWAII_AREA_ROWS).then_some(Self { x, y })
    }

    pub fn world_origin(self) -> (i32, i32) {
        (
            i32::from(self.x) * i32::from(HAWAII_SECTOR_COLUMNS) * HAWAII_SECTOR_SIZE,
            i32::from(self.y) * i32::from(HAWAII_SECTOR_ROWS) * HAWAII_SECTOR_SIZE,
        )
    }

    pub fn bank_relative_path(self) -> PathBuf {
        PathBuf::from(format!("Area-{}", self.x))
            .join(format!("Area-{}-{}", self.x, self.y))
            .join(format!("Area-{}-{}.bnk", self.x, self.y))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HawaiiSectorNeighborDirection {
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl HawaiiSectorNeighborDirection {
    pub const ALL: [Self; 6] = [
        Self::East,
        Self::West,
        Self::NorthEast,
        Self::NorthWest,
        Self::SouthEast,
        Self::SouthWest,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HawaiiSectorCell {
    pub area: HawaiiAreaCell,
    pub x: u8,
    pub y: u8,
}

impl HawaiiSectorCell {
    pub fn new(area_x: u8, area_y: u8, x: u8, y: u8) -> Option<Self> {
        let area = HawaiiAreaCell::new(area_x, area_y)?;
        (x < HAWAII_SECTOR_COLUMNS && y < HAWAII_SECTOR_ROWS).then_some(Self { area, x, y })
    }

    pub fn world_origin(self) -> (i32, i32) {
        let (area_x, area_z) = self.area.world_origin();
        let stagger = if self.y & 1 == 1 {
            HAWAII_SECTOR_SIZE / 2
        } else {
            0
        };
        (
            area_x + i32::from(self.x) * HAWAII_SECTOR_SIZE + stagger,
            area_z + i32::from(self.y) * HAWAII_SECTOR_SIZE,
        )
    }

    pub fn bank_relative_path(self) -> PathBuf {
        PathBuf::from(format!("Area-{}", self.area.x))
            .join(format!("Area-{}-{}", self.area.x, self.area.y))
            .join(format!(
                "Sector-{}-{}-{}-{}.bnk",
                self.area.x, self.area.y, self.x, self.y
            ))
    }

    pub fn world_center(self) -> (f32, f32) {
        let (x, z) = self.world_origin();
        let half = HAWAII_SECTOR_SIZE as f32 * 0.5;
        (x as f32 + half, z as f32 + half)
    }

    pub fn from_world_position(world_x: f32, world_z: f32) -> Option<Self> {
        if !world_x.is_finite() || !world_z.is_finite() || world_x < 0.0 || world_z < 0.0 {
            return None;
        }

        let cell_size = HAWAII_SECTOR_SIZE as f32;
        let area_width = f32::from(HAWAII_SECTOR_COLUMNS) * cell_size;
        let area_depth = f32::from(HAWAII_SECTOR_ROWS) * cell_size;

        let mut area_x = (world_x / area_width) as i32;
        let area_y = (world_z / area_depth) as i32;
        if area_x < 0
            || area_y < 0
            || area_x >= i32::from(HAWAII_AREA_COLUMNS)
            || area_y >= i32::from(HAWAII_AREA_ROWS)
        {
            return None;
        }

        let sector_y = ((world_z - area_y as f32 * area_depth) / cell_size) as i32;
        if sector_y < 0 || sector_y >= i32::from(HAWAII_SECTOR_ROWS) {
            return None;
        }

        let mut local_x = world_x - area_x as f32 * area_width;
        if sector_y & 1 == 1 {
            local_x -= cell_size * 0.5;
            if local_x < 0.0 {
                area_x -= 1;
                if area_x < 0 {
                    return None;
                }
                local_x = world_x - area_x as f32 * area_width - cell_size * 0.5;
            }
        }

        let sector_x = (local_x / cell_size) as i32;
        if sector_x < 0
            || sector_x >= i32::from(HAWAII_SECTOR_COLUMNS)
            || area_x >= i32::from(HAWAII_AREA_COLUMNS)
        {
            return None;
        }

        Self::new(area_x as u8, area_y as u8, sector_x as u8, sector_y as u8)
    }

    pub fn neighbor(self, direction: HawaiiSectorNeighborDirection) -> Option<Self> {
        let mut area_x = i32::from(self.area.x);
        let mut area_y = i32::from(self.area.y);
        let mut sector_x = i32::from(self.x);
        let mut sector_y = i32::from(self.y);
        let even_row = self.y & 1 == 0;

        match direction {
            HawaiiSectorNeighborDirection::East => {
                sector_x += 1;
                if sector_x >= i32::from(HAWAII_SECTOR_COLUMNS) {
                    sector_x = 0;
                    area_x += 1;
                }
            }
            HawaiiSectorNeighborDirection::West => {
                sector_x -= 1;
                if sector_x < 0 {
                    sector_x = i32::from(HAWAII_SECTOR_COLUMNS) - 1;
                    area_x -= 1;
                }
            }
            HawaiiSectorNeighborDirection::NorthEast | HawaiiSectorNeighborDirection::SouthEast => {
                if !even_row {
                    sector_x += 1;
                    if sector_x >= i32::from(HAWAII_SECTOR_COLUMNS) {
                        sector_x = 0;
                        area_x += 1;
                    }
                }
                if matches!(direction, HawaiiSectorNeighborDirection::NorthEast) {
                    sector_y -= 1;
                    if sector_y < 0 {
                        sector_y = i32::from(HAWAII_SECTOR_ROWS) - 1;
                        area_y -= 1;
                    }
                } else {
                    sector_y += 1;
                    if sector_y >= i32::from(HAWAII_SECTOR_ROWS) {
                        sector_y = 0;
                        area_y += 1;
                    }
                }
            }
            HawaiiSectorNeighborDirection::NorthWest | HawaiiSectorNeighborDirection::SouthWest => {
                if even_row {
                    sector_x -= 1;
                    if sector_x < 0 {
                        sector_x = i32::from(HAWAII_SECTOR_COLUMNS) - 1;
                        area_x -= 1;
                    }
                }
                if matches!(direction, HawaiiSectorNeighborDirection::NorthWest) {
                    sector_y -= 1;
                    if sector_y < 0 {
                        sector_y = i32::from(HAWAII_SECTOR_ROWS) - 1;
                        area_y -= 1;
                    }
                } else {
                    sector_y += 1;
                    if sector_y >= i32::from(HAWAII_SECTOR_ROWS) {
                        sector_y = 0;
                        area_y += 1;
                    }
                }
            }
        }

        if area_x < 0
            || area_y < 0
            || area_x >= i32::from(HAWAII_AREA_COLUMNS)
            || area_y >= i32::from(HAWAII_AREA_ROWS)
        {
            return None;
        }

        Self::new(area_x as u8, area_y as u8, sector_x as u8, sector_y as u8)
    }

    pub fn neighborhood(self, radius: u8) -> Vec<Self> {
        let mut ordered = vec![self];
        let mut frontier = vec![self];

        for _ in 0..radius {
            let mut next_frontier = Vec::new();
            for cell in frontier {
                for direction in HawaiiSectorNeighborDirection::ALL {
                    let Some(neighbor) = cell.neighbor(direction) else {
                        continue;
                    };
                    if !ordered.contains(&neighbor) {
                        ordered.push(neighbor);
                        next_frontier.push(neighbor);
                    }
                }
            }
            frontier = next_frontier;
            if frontier.is_empty() {
                break;
            }
        }

        ordered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_grid_transform_and_paths() {
        let sector = HawaiiSectorCell::new(4, 3, 2, 1).unwrap();
        assert_eq!(sector.world_origin(), (26_496, 19_200));
        assert_eq!(
            sector.bank_relative_path(),
            PathBuf::from("Area-4/Area-4-3/Sector-4-3-2-1.bnk")
        );
        assert!(HawaiiSectorCell::new(11, 0, 0, 0).is_none());
        assert!(HawaiiSectorCell::new(0, 0, 8, 0).is_none());
    }

    #[test]
    fn world_position_inverse_matches_confirmed_retail_cell_mapping() {
        for cell in [
            HawaiiSectorCell::new(4, 3, 2, 2).unwrap(),
            HawaiiSectorCell::new(4, 3, 2, 3).unwrap(),
            HawaiiSectorCell::new(5, 3, 0, 3).unwrap(),
        ] {
            let (x, z) = cell.world_center();
            assert_eq!(HawaiiSectorCell::from_world_position(x, z), Some(cell));
        }

        assert_eq!(HawaiiSectorCell::from_world_position(-1.0, 100.0), None);
        assert_eq!(HawaiiSectorCell::from_world_position(100.0, -1.0), None);

        let odd_row_area_edge = HawaiiSectorCell::new(4, 3, 7, 3).unwrap();
        let (origin_x, origin_z) = odd_row_area_edge.world_origin();
        assert_eq!(
            HawaiiSectorCell::from_world_position(
                origin_x as f32 + HAWAII_SECTOR_SIZE as f32 * 0.5,
                origin_z as f32 + 10.0,
            ),
            Some(odd_row_area_edge)
        );
    }

    #[test]
    fn every_retail_addressable_sector_center_roundtrips_through_world_position() {
        let retail_world_width =
            f32::from(HAWAII_AREA_COLUMNS * HAWAII_SECTOR_COLUMNS) * HAWAII_SECTOR_SIZE as f32;

        for area_y in 0..HAWAII_AREA_ROWS {
            for area_x in 0..HAWAII_AREA_COLUMNS {
                for sector_y in 0..HAWAII_SECTOR_ROWS {
                    for sector_x in 0..HAWAII_SECTOR_COLUMNS {
                        let cell =
                            HawaiiSectorCell::new(area_x, area_y, sector_x, sector_y).unwrap();
                        let (world_x, world_z) = cell.world_center();

                        if world_x >= retail_world_width {
                            assert_eq!(
                                HawaiiSectorCell::from_world_position(world_x, world_z),
                                None,
                                "retail area-grid precheck should reject the staggered outer half-cell"
                            );
                        } else {
                            assert_eq!(
                                HawaiiSectorCell::from_world_position(world_x, world_z),
                                Some(cell),
                                "failed for area ({area_x}, {area_y}) sector ({sector_x}, {sector_y})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn confirmed_six_way_neighbor_topology_matches_staggered_rows() {
        let center = HawaiiSectorCell::new(4, 3, 2, 2).unwrap();
        let (center_x, center_z) = center.world_origin();
        let expected = [
            (HawaiiSectorNeighborDirection::East, (768, 0)),
            (HawaiiSectorNeighborDirection::West, (-768, 0)),
            (HawaiiSectorNeighborDirection::NorthEast, (384, -768)),
            (HawaiiSectorNeighborDirection::NorthWest, (-384, -768)),
            (HawaiiSectorNeighborDirection::SouthEast, (384, 768)),
            (HawaiiSectorNeighborDirection::SouthWest, (-384, 768)),
        ];

        for (direction, delta) in expected {
            let neighbor = center.neighbor(direction).unwrap();
            let (x, z) = neighbor.world_origin();
            assert_eq!((x - center_x, z - center_z), delta);
        }
    }

    #[test]
    fn confirmed_odd_row_diagonal_identities_match_retail_topology() {
        let center = HawaiiSectorCell::new(4, 3, 2, 3).unwrap();
        assert_eq!(
            center.neighbor(HawaiiSectorNeighborDirection::NorthEast),
            HawaiiSectorCell::new(4, 3, 3, 2)
        );
        assert_eq!(
            center.neighbor(HawaiiSectorNeighborDirection::NorthWest),
            HawaiiSectorCell::new(4, 3, 2, 2)
        );
        assert_eq!(
            center.neighbor(HawaiiSectorNeighborDirection::SouthEast),
            HawaiiSectorCell::new(4, 3, 3, 4)
        );
        assert_eq!(
            center.neighbor(HawaiiSectorNeighborDirection::SouthWest),
            HawaiiSectorCell::new(4, 3, 2, 4)
        );

        let east_edge = HawaiiSectorCell::new(4, 3, 7, 3).unwrap();
        assert_eq!(
            east_edge.neighbor(HawaiiSectorNeighborDirection::NorthEast),
            HawaiiSectorCell::new(5, 3, 0, 2)
        );
    }

    #[test]
    fn neighbors_wrap_across_area_boundaries_without_changing_identity_rules() {
        let east_edge = HawaiiSectorCell::new(4, 3, 7, 2).unwrap();
        assert_eq!(
            east_edge.neighbor(HawaiiSectorNeighborDirection::East),
            HawaiiSectorCell::new(5, 3, 0, 2)
        );

        let north_edge = HawaiiSectorCell::new(4, 3, 2, 0).unwrap();
        assert_eq!(
            north_edge.neighbor(HawaiiSectorNeighborDirection::NorthEast),
            HawaiiSectorCell::new(4, 2, 2, 7)
        );
        assert_eq!(
            north_edge.neighbor(HawaiiSectorNeighborDirection::NorthWest),
            HawaiiSectorCell::new(4, 2, 1, 7)
        );
    }

    #[test]
    fn neighborhood_grows_by_hex_rings_without_duplicates() {
        let center = HawaiiSectorCell::new(4, 3, 3, 3).unwrap();
        let radius_zero = center.neighborhood(0);
        let radius_one = center.neighborhood(1);
        let radius_two = center.neighborhood(2);

        assert_eq!(radius_zero, vec![center]);
        assert_eq!(radius_one.len(), 7);
        assert_eq!(radius_two.len(), 19);
        assert_eq!(&radius_one, &radius_two[..radius_one.len()]);

        let mut unique = radius_two.clone();
        unique.sort_by_key(|cell| (cell.area.y, cell.area.x, cell.y, cell.x));
        unique.dedup();
        assert_eq!(unique.len(), radius_two.len());
    }

    #[test]
    fn neighborhood_crosses_area_boundaries_through_canonical_neighbors() {
        let center = HawaiiSectorCell::new(4, 3, 7, 3).unwrap();
        let neighborhood = center.neighborhood(1);
        assert!(neighborhood.contains(&HawaiiSectorCell::new(5, 3, 0, 3).unwrap()));
        assert!(neighborhood.contains(&HawaiiSectorCell::new(5, 3, 0, 2).unwrap()));
        assert!(neighborhood.contains(&HawaiiSectorCell::new(5, 3, 0, 4).unwrap()));
    }

    #[test]
    fn neighbors_fail_closed_at_hawaii_grid_edges() {
        let north_west = HawaiiSectorCell::new(0, 0, 0, 0).unwrap();
        assert_eq!(
            north_west.neighbor(HawaiiSectorNeighborDirection::West),
            None
        );
        assert_eq!(
            north_west.neighbor(HawaiiSectorNeighborDirection::NorthWest),
            None
        );

        let south_east = HawaiiSectorCell::new(10, 8, 7, 7).unwrap();
        assert_eq!(
            south_east.neighbor(HawaiiSectorNeighborDirection::East),
            None
        );
        assert_eq!(
            south_east.neighbor(HawaiiSectorNeighborDirection::SouthEast),
            None
        );
    }
}
