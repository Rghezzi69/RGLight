# RGLight

Free, open-source lighting design software for **Windows 11, macOS and Linux**, written in Rust.

- **Free to use**: dual-licensed MIT OR Apache-2.0. Use it privately or commercially, share it, modify it. No account, licence key, telemetry or registration.
- **Free to import any luminaire**: reads IES LM-63 (`.ies`, all revisions 1986–2019) and EULUMDAT (`.ldt`) from any manufacturer. Files are never locked to a vendor catalogue. Import files one by one, several at once, a whole folder, or by drag-and-drop. The parsers are tolerant: a file that bends the standard still loads where possible, and each problem is reported as a warning instead of the file being rejected.

## Status (0.5)

| Area | State |
|---|---|
| IES LM-63-1986/1991/1995/2002/2019 | ✅ keywords, `[MORE]`, TILT=NONE/INCLUDE/file, feet/metres, absolute (LED) photometry, ballast factors, truncated files padded with a warning |
| EULUMDAT | ✅ all symmetry indicators (0–4), cd/klm → cd, decimal commas |
| Photometry | ✅ Type C bilinear interpolation with symmetry, flux integration, polar diagram. Types A/B are read, but their orientation still needs checking against reference files |
| Geometry | ✅ several rooms per project (add, copy, rename, remove; each with its own luminaires, windows and settings; rooms on the same floor plan are shown around the one being edited, and in 3D with "Whole floor"; doors and internal glazing between rooms let electric light and daylight pass from one room to the next); rectangular, L-shaped or custom room outlines (any simple polygon); flat, single-slope or pitched ceilings (ridge or slope drawn on the plan, used in every calculation and in 3D); furniture boxes (desks, cabinets, partitions) that cast shadows and reflect light, draggable on the plan |
| Luminaire placement | ✅ any number of groups, each with its own luminaire type, mounting height (or on the ceiling, following a slope), rotation, tilt, dimming and on/off; arrays over the room or a chosen area; individual luminaires placed by clicking, dragged, deleted with right-click; snapping to a step and alignment guides with other luminaires and room features, live distances to the walls, and Arrange tools (row, column, space evenly, centre in room, copy with offset); multi-selection across groups (click, Ctrl/Shift+click, box drag, Ctrl+A) to move, nudge with the arrow keys, rotate, arrange, duplicate or delete together; each placed luminaire can be turned on its own (R key) and moved to another group; plan symbols drawn to scale from the luminous opening |
| Calculation | ✅ direct plus reflected light (radiosity on walls, ceiling and floor with your reflectances), near-field split of large luminaires (closer than 5× their luminous size), accuracy checked against analytical test cases modelled on CIE 171:2006 (see [VALIDATION.md](VALIDATION.md)), EN 12464-1 grid spacing, maintenance factor, Ē / Emin / Emax / U₀, wall and ceiling averages, power density |
| Results | ✅ wall grids (each wall, unfolded elevations), ceiling grid, cylindrical illuminance at eye height, UGR (CIE 117 formula, observer survey in 4 directions), EN 12464-1 check against a chosen room/task type (editable requirements) |
| Task areas and grids | ✅ EN 12464-1 task areas (rotatable, own requirement, 0.5 m surrounding band checked), one click on all desks, drawn on the plan by dragging; free horizontal or vertical calculation grids; colour maps in Results |
| Layout | ✅ regular rows × columns array, rotation, tilt |
| Quick Calculator | ✅ rectangular room, target average (at least, nearest or at most), rows or columns fixed if wanted; the real calculation on each layout gives count, rows × columns, Ē, Emin, U₀, spacings, spacing-to-height and W/m²; three layouts compared; create the room in the project |
| Luminaire database | ✅ one collection for every project: add files or folders (copies kept, duplicates skipped), sort, search and filter (manufacturer, kind of light, lumens, favourites, collections, recently used), lumens, watts, lm/W, beam angle, share of light down, colour temperature and size, polar curve, your own label, tag and notes; "Use in project" |
| Projects | ✅ `.rglight` files (open JSON; older `.lightplan` files still open) that embed the original photometric files, so a project can be shared on its own; `*` in the title bar marks unsaved changes, and closing, New or Open asks whether to save them first |
| Undo / redo | ✅ Edit menu, Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z, ⌘Z / ⇧⌘Z on macOS), Ctrl+S to save; covers every project change (fields, dragging, placing, deleting, importing); a drag or a typed value is one step; 200 steps |
| UI | ✅ plan view with false colours, iso-lines (round steps or your own values) and a grid of values with the lowest and highest marked, colour highlights for values below, above or between levels, a preview of the iso-lines with one more luminaire while placing, hover readout, legend; 3D view (orbit, pan, zoom) with false-colour or photo-like brightness shading and automatic wall cut-away, hover read-out of illuminance and luminance, PNG export |
| CAD floor plans | ✅ File → Import DXF floor plan… (or drop a `.dxf`): lines, polylines with arcs, arcs, circles, ellipses, splines and blocks (nested and arrayed), with layers (switched-off layers start hidden) and units from the file. The plan is shown behind the room; click inside a closed outline to make it the room, or click the room's corners, snapping to the drawing's corners and lines (Shift for right angles). The plan view zooms with the wheel and pans with the middle button. DWG is not read: save as DXF. "Find windows" adds a window for each window drawn along the room's walls (recognised by a layer or block name such as WINDOW, WIN…, GLAZ…, FENSTER, FENÊTRE, VENTANA). The drawing is also shown on the floor in 3D and on the plan pages of the PDF report |
| Windows and daylight | ✅ windows in any wall and rooflights in the ceiling, glazed (transmittance, frame and dirt allowances, less light at oblique angles) or open, with a reveal or well depth that cuts the sky and sun seen through them; buildings and walls outside (drawn and dragged on the plan, shown in 3D) that hide the sky and the sun and reflect light in from their faces; drawn and dragged on the plan (windows slide along the walls and round corners), shown in 3D. Daylight factor under the CIE standard overcast or uniform sky with light from the ground outside and reflected inside the room; plan and 3D can show daylight instead of electric light; EN 17037 daylight provision check (minimum, medium, high) for the site's median external illuminance |
| Sunlight | ✅ place (city list or latitude/longitude), time zone, date and time, plan orientation (north arrow on the plan) and a clear, partly cloudy or overcast sky, spread over the sky by the Perez all-weather sky or any of the 15 CIE standard general skies (ISO 15469); sun position to about 0.01°, sunrise and sunset; direct sun through windows and rooflights with shadows from walls and furniture, plus sky, ground and reflected light, in lux; plan and 3D can show sunlight, with the share of the workplane in direct sun; hours of direct sun through the day on the workplane, the room surfaces and each window, with the EN 17037 exposure to sunlight check; over a year (Perez sky hour by hour): hours of sun, and with a free EPW weather file daylight autonomy, IES LM-83 sDA and ASE, the EN 17037 hourly method and BRE 209 sunlight hours, on the plan, in 3D and in the report; overhangs and side fins, and blinds closed by the IES LM-83 rule; play the sun from sunrise to sunset; sunlight and hours-of-sun pages in the report |
| Emergency lighting | ✅ EN 1838:2024: maintained and non-maintained emergency luminaires with their emergency output; escape routes drawn on the plan, the open (anti-panic) area, high-risk task areas, safety equipment on the walls, disability glare, escape signs (viewing distance and line of sight along each route) and the two-luminaire rule (BS 5266-1), with direct light only; shown on the plan, in 3D and in the PDF report. Not checked: duration, response time, colour rendering and which way signs point |
| Outdoor sites | ✅ a room can be an outdoor site (car park, yard, square): its outline is the site boundary, luminaires stand on poles of their mounting height, the ground grid gets direct light only (Ē, Emin, Emax, U₀, Emin/Emax); any group can be aimed at a point (x, y, height); CIE 150 obtrusive light: vertical illuminance on the property line from the ground up, against the environmental zone's limit (E1–E4) before and after curfew, with groups marked as still lit after curfew; on the plan (edges coloured, aim lines), in 3D (ground, poles, luminaires) and in the PDF report. Not yet: upward light ratio, intensity towards neighbours, roadway (EN 13201), sports |
| Reports | ✅ File → Export PDF report…: cover with key results and the EN 12464-1 verdict (with several rooms: a table of rooms with their results and totals, then each room's pages), room data and luminaire schedule, vector plan with false colour, iso-lines and values as shown on screen, task areas and luminaires, result tables, the full EN 12464-1 check, a data sheet with polar curve for each luminaire type, and calculation notes. Fonts embedded; all drawings are vector |

See [ROADMAP.md](ROADMAP.md) for what comes next.

## Download

Ready-made versions are on the [Releases page](https://github.com/Rghezzi69/RGLight/releases/latest):

- **Windows 10 and 11:** the `setup.exe` installer (no administrator rights needed), or the `.zip` to run without installing.
- **macOS 11 or later (Apple Silicon):** the `.dmg`.
- **Linux:** the `.deb` for Debian, Ubuntu and similar, or the `.tar.gz`.

RGLight is not code-signed. Windows may show a SmartScreen warning the first time (More info → Run anyway), and on macOS open it with right-click → Open. See [CHANGELOG.md](CHANGELOG.md) for what changed in each version.

## Build and run

Install Rust from <https://rustup.rs>, then:

```sh
cargo run --release -p rglight-app            # start the app
cargo run --release -p rglight-app -- a.ies b.ldt   # open files on start
cargo test --workspace                          # run the tests
```

Linux needs the usual desktop development packages, e.g. on Debian/Ubuntu:
`sudo apt install libxkbcommon-dev libwayland-dev libgtk-3-dev`.

## Layout

```
crates/photometry     IES + EULUMDAT parsers, candela interpolation (no GUI deps)
crates/calc           lighting calculations (glam + rayon)
crates/cad            DXF floor-plan reader (no dependencies)
crates/rglight-app   desktop app (egui/eframe on wgpu: DirectX 12 / Metal / Vulkan)
```

The calculation engine has no GUI dependencies, so it can be validated on
its own (for example against the CIE 171:2006 test cases) and reused from
other front-ends.

## Coordinate conventions

World: X = room length, Y = room width, Z = up (metres). Luminaire local frame:
C0 along +X, C90 along +Y, nadir along −Z. *Rotation* turns C0 toward +Y about
the vertical; *tilt* rotates the luminaire about its own C90 axis.

## Licence

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT), at your option. Contributions are accepted under the same terms.
