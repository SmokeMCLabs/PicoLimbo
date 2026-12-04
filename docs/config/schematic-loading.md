# Schematic Loading <Badge type="warning" text="1.8, 1.13+" />

PicoLimbo includes experimental world features that allow you to customize the spawn environment and load a custom structure using schematic files.

> [!WARNING]
> This feature is work in progress and **only works with Minecraft client version 1.8 and 1.13 and above** as of now.
> It may cause crashes or instability. While bug reports are welcome, expect issues and test thoroughly before production
> use. Work on getting it to work for versions 1.9 to 1.12.2 is still in progress.

![Limbo's loaded from a schematic file](/world.png)
> Loading of Loohp's Limbo [spawn.schem](https://github.com/LOOHP/Limbo/blob/master/spawn.schem) file inside PicoLimbo.

## Schematic File

Load `.schem` files to customize the spawn location. PicoLimbo implements version 2 and version 3 of
[SpongePowered's schematic specification](https://github.com/SpongePowered/Schematic-Specification). Older schematics
exported with MCEdit or WorldEdit 6 (before 1.13) with the `.schematic` extension can be loaded directly as well: their
numeric block ids are converted to modern block states when the server starts. If you have a schematic file exported
using Litematica for example, you will have to [convert it to a supported format first](../tutorials/schematic-conversion.md).

:::code-group
```toml [server.toml] {2}
[world.experimental]
schematic_file = "spawn.schem"
```
:::

The schematic will be loaded with its minimum corner placed at world coordinates 0,0,0, extending in the positive x, y, and z directions.

You can create compatible schematic files using WorldEdit with the following command:

```
//schem save <filename> sponge.3
```

To disable schematic loading:

:::code-group
```toml [server.toml] {2}
[world.experimental]
schematic_file = ""
```
:::

### Known Limitations

Here's a list of what does not work when loading a schematic:
- **Entities**: Armor stands, item frames, mobs, and other entities
- **Light engine**: Lighting is approximate and may not match Minecraft's exact calculations (only for 1.18+)
- **Movement mechanics**: Ladder climbing or elytra does not work
- **Block interactions**: Opening a door only half-opens it, buttons and pressure plates does not reset
- **Unknown blocks**: If your client doesn't support certain blocks (like newer ones or renamed types such as `grass` → `short_grass` in 1.20.3), they’ll appear as stone blocks instead
- **Block entities**: May not load before 1.16
- **`.schematic` files**: Entities are ignored. Block ids added by mods or unknown to 1.12.2 are replaced by air
- **1.8 clients**: Blocks added after 1.8 appear as stone, block entities (signs, heads, banners...) are not sent and
  lighting is always full bright

## View Distance

Configure how many chunks are sent to clients. Defaults to 2. The view distance should match or exceed your schematic's size in chunks.

:::code-group
```toml [server.toml] {2}
[world.experimental]
view_distance = 2
```
:::
