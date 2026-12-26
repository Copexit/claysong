//! What the output size's sites read and write (crate::output): the sizes the game ships, the render targets' pool and
//! the heaps that hold it, and the registers and fields each site's instruction left its values in.

use crate::mem::Field;

/// The display size the game ships: 2560 x 1440.
pub const SHIPPED: (u32, u32) = (2560, 1440);

/// The render targets' GPU pool as the game ships it (sized for 2560 x 1440).
pub const POOL: u64 = 0x1310_0000;
/// The "Graphics" module heap that holds the pool, as made the first time ...
pub const GRAPHICS_HEAP: u64 = 0x3490_0000;
/// ... and as kept after it, a little smaller.
pub const GRAPHICS_HEAP_KEPT: u64 = 0x348f_fe20;

/// `output.windowSize` (after nnMain's movk): the display size, width | height << 32, in x8.
pub const WINDOW_SIZE_REG: usize = 8;

/// `output.displayList` (after f_810a7b70 keeps its config): the config is x20 ...
pub const DISPLAY_CONFIG_REG: usize = 20;
/// ... and its docked size list's first entry is its +8 (width) ...
pub const DISPLAY_FIRST_WIDTH: Field<u32> = Field::new(8);
/// ... and +12 (height).
pub const DISPLAY_FIRST_HEIGHT: Field<u32> = Field::new(12);
/// ... and its handheld size list's first entry is its +72 (width) ...
pub const DISPLAY_HANDHELD_FIRST_WIDTH: Field<u32> = Field::new(72);
/// ... and +76 (height).
pub const DISPLAY_HANDHELD_FIRST_HEIGHT: Field<u32> = Field::new(76);
/// Static display-max resolution table `table[4]` width (1920, handheld max in `f_8114c5e0`).
pub const HANDHELD_MAX_WIDTH_ADDR: u64 = 0x83f7_8560;
/// Static display-max resolution table `table[4]` height (1080, handheld max in `f_8114c5e0`).
pub const HANDHELD_MAX_HEIGHT_ADDR: u64 = 0x83f7_8564;

/// `output.sceneSize` (after the ldp of BaseResolution): the 3D's largest width in w24 ...
pub const SCENE_WIDTH_REG: usize = 24;
/// ... and height in w25.
pub const SCENE_HEIGHT_REG: usize = 25;
/// `output.sceneWidth`, `output.sceneHeight` (after a `mov w8, #<float>`): the constant's bits in w8.
pub const SCENE_CONSTANT_REG: usize = 8;

/// `output.rtPool` (before f_836ce9d0 reads it): the graphics config is x19 ...
pub const POOL_CONFIG_REG: usize = 19;
/// ... and the pool's size is its +1464.
pub const POOL_SIZE: Field<u64> = Field::new(1464);

/// `output.graphicsHeap`, `output.afterGraphicsHeap` (before the heap is made), `output.graphicsHeapUse` (before the
/// use is taken off the budget): the size, or the use, in x0.
pub const HEAP_SIZE_REG: usize = 0;
/// `output.graphicsHeapUse`: the module budgets' array is x21 ...
pub const BUDGETS_REG: usize = 21;
/// ... and the module's index in it x22 (8 bytes an entry, the configured size).
pub const BUDGET_INDEX_REG: usize = 22;
