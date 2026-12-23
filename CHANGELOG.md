# Changelog

Notable changes to RGLight, newest first. Dates are when the version was released.

## [Unreleased]

- Quick Calculator (Tools → Quick Calculator…): how many luminaires a rectangular room needs. Enter
  the room (sizes, workplane, suspension, reflectances, maintenance factor), pick a luminaire from
  the project or the database and the average wanted: at least, as near as possible, or at most.
  Rows and columns can be fixed. RGLight's own calculation (direct and reflected light) is run on
  the layouts, so Ē, Emin, U₀, spacings, spacing-to-height and W/m² are the real figures, not table
  estimates. Up to three layouts side by side; "Create this room in the project" turns one into a
  room (the empty starting room, or a new one) with the array placed.
- Luminaire database (File → Luminaire database…, or "Database…" above the project's luminaires): one
  collection of IES and LDT files for every project. Add files or whole folders with their
  subfolders (or drop them on the window); RGLight keeps its own copy of each file and skips files
  it already has. A list you can sort and search, with manufacturer, name, lumens, watts, lm/W, beam
  angle, the share of light going down, colour temperature and size; filters by manufacturer, kind
  of light, lumens, favourites, collections and recently used. The details panel shows the figures,
  a polar curve and every detail in the file, and keeps your own label, tag, notes, favourite and
  collections. "Use in project" (or a double-click) puts it in the project, which still embeds its
  own copy of the file. Files imported into a project are kept in the database too (can be
  switched off).
- Photometry: beam angle (to half the peak) and the share of light going downwards.

## [0.5.0] - 2026-12-23

- Iso-lines and a grid of values on the plan, the task-area and wall grids under Results, and the
  PDF report. Each can be switched on or off with the false colours. Iso-lines are at round steps or
  at values you type, labelled, coloured by value or black. Values are spaced so they do not overlap.
  The lowest value has a blue box and the highest a red box. The settings are saved with the
  project; older files open with false colours and values, as before.
- Highlights: values below a level, at least a level, or between two levels, each in a colour you
  choose. The values take the colour, or the whole cells with "Fill the highlighted cells"; the
  first rule a value meets wins. Shown on the plan, the Results grids and the PDF report, with a key.
- Preview while placing: with Place luminaires and iso-lines on, dashed lines show the room with
  one more luminaire under the pointer, before you click, with the average, the minimum and U0 before
  and after. The new luminaire counts with its direct light and furniture shadows; the light it
  would reflect is left out of the preview. Iso-lines already follow a luminaire you drag.

- Daylight through doors over a year: hours of sun over the day and the year, daylight
  autonomy, sDA, ASE and the EN 17037 hourly method count the sun and daylight that come
  through doors and internal glazing from the rooms next door, with the light reflected back
  and forth between the rooms. A room with no windows of its own gets them too. Rooms
  further away are left out, and the blinds of the rooms next door stay open.
- New accuracy case TC24 (the year through a door).
- Outdoor sites: a room can be an outdoor site (a car park, yard or square). Its outline is
  the site boundary and the ground is lit by luminaires on poles, with direct light only;
  ground grid with Ē, Emin, Emax, U₀ and Emin/Emax, on the plan, in 3D (poles, luminaires
  and ground) and in the PDF report.
- Aiming: any luminaire group can be aimed at a point (x, y, height), turning and tilting
  each luminaire so its downward axis points there; shown on the plan as dashed aim lines.
- Obtrusive light (CIE 150): vertical illuminance on the property line, facing into the
  site, from the ground up to a chosen height, against the environmental zone's limit
  before and after curfew (groups can be marked as still lit after curfew). Each edge is
  coloured on the plan and in 3D, and listed in the report.
- Project files are now version 16.

## [0.4.0] - 2026-12-22

New since 0.3.0: blinds and shading, sky types, daylight between rooms, emergency lighting, and
escape signs with the two-luminaire rule. Projects save as version 15, which 0.3.0 cannot open.

- Emergency lighting to EN 1838:2024. A luminaire group can be maintained (lit in normal use and
  in an emergency) or non-maintained (lit only in an emergency, and dark in normal use), with
  its emergency output as a share of normal output. Under "Emergency lighting" a room can be
  checked: escape routes drawn on the plan with a width (at least 1 lx across the middle of the
  route, at most 40:1), the open area (at least 0.5 lx on the floor 0.5 m clear of the walls,
  40:1), high-risk task areas (10 % of the task illuminance and at least 15 lx, uniformity 0.1),
  safety equipment on the walls (first aid points, fire alarm call points, fire-fighting
  equipment: at least 5 lx vertical, with a luminaire within 2 m), and disability glare
  (intensity 60°–90° from the downward vertical against the limit for the mounting height).
  Direct light only, with shadows from furniture, times an emergency maintenance factor. The
  plan, 3D and the PDF report can show the emergency light; the report lists every check.
  The glare limits above 3 m mounting height were taken from secondary sources.
- Escape signs on the walls, flat or sticking out with two faces, lit from inside or outside.
  Each is recognised up to 200 (lit from inside) or 100 (lit from outside) times its pictogram
  height; the plan shows how far, and marks in orange the parts of a route with no sign in
  view (in front of a face, near enough, no wall in between). A sign lit from outside needs an
  emergency luminaire within 2 m and at least 2 cd/m² on its green.
- Two-luminaire rule (BS 5266-1): at least two emergency luminaires, and with any one of them
  failed every escape route and the open area still gets some light.
- Project format version 15.
- Shading: an overhang above a window (depth, height above the head, how far it runs past the
  sides) and fins at its sides. They block the sky, the ground and the sun, and show on the
  plan, in 3D and in the report.
- Blinds: a window or rooflight can have blinds, with the share of light they pass when
  closed (20 % to start). Closed, they keep the sun out and pass that share of the light on
  the window evenly. Under Sunlight the blinds can be open, closed or automatic: closed by
  the IES LM-83 rule while more than 2 % of the workplane gets over 1000 lx of direct sun.
  Over a year they close by the same rule hour by hour, so daylight autonomy and sDA count
  them (ASE and the EN 17037 hourly method have them open); the hours each window's blinds
  are closed are shown and reported.
- Fixed: a building outside or a fin standing on a window's edge could be missed where it
  hid only a thin strip of the window.
- New accuracy case TC21 (shading and blinds).
- Sky types: under Sunlight, a sky model spreads the sky's light over the sky: the Perez
  all-weather sky (the default), which brightens round the sun and towards the horizon as
  the sky clears, or any of the 15 CIE standard general skies (ISO 15469), from overcast to
  clear. The earlier uniform sky stays as a choice. Projects from earlier versions open with
  the Perez sky, so their sunlight results change.
- The year's calculation uses the Perez sky for every hour, from the weather file's direct
  and diffuse light, instead of a uniform or overcast sky. Results of the year change.
- New accuracy case TC22 (CIE general skies and the Perez sky). TC20's limit for one hour
  of the year is now 3 %, as the sky between the points of the sky grid is interpolated.
- Daylight between rooms: daylight passes through doors and internal glazing, as electric
  light does. A point sees the sky, the ground and buildings outside through a window of the
  room next door and the opening between the rooms, the sun shines through both, and the
  daylight reflected next door comes through too. A room with no windows of its own gets a
  daylight factor and sunlight from its neighbours. Hours of sun and the year still count
  only a room's own windows and rooflights.
- The plan shows two decimals for values under 1 (such as a daylight factor of 0.02 % in a
  room lit only through a door), so they no longer all read 0.0.
- Light reflected in the room next door now reaches a room as the light of the surfaces seen
  through the opening, so it keeps its direction, instead of being spread evenly from the
  opening. Electric light between rooms changes a little: in the hardest check (one room
  cut in two by a fully open wall), the far half was up to 4.5 % low and now matches within
  0.1 %.
- New accuracy case TC23 (daylight between rooms); TC19's limit is now 1 %.

## [0.3.0] - 2026-12-21

New since 0.2.0: the sun over a day and over a year, and the whole floor with light between rooms.

- Hours of sun: the hours of direct sun through the chosen day on the workplane, on every
  surface in 3D and at each window's EN 17037 reference point, with the EN 17037 exposure
  to sunlight check (minimum 1.5 h, medium 3 h, high 4 h) and a page in the report. Sun
  lower than a chosen altitude can be left out.
- Play the day: the sun moves from sunrise to sunset on the plan and in 3D, without
  changing the project's time; "Keep this time" sets it. Changing only the time no longer
  recalculates the electric light.
- The view selector wraps onto a second line when the window is narrow.
- New accuracy case TC18 (hours of sun).
- Doors and internal openings: "Door" in the openings list, and windows can lead into
  another room (internal glazing). Rooms taken from the same floor plan are joined where
  a door in one room's wall faces the next room's wall (at most 0.6 m apart), and their
  electric light is calculated together: luminaires next door shine in through the
  opening, and light reflected onto it passes on. A door with no room behind it is
  flagged. Doors do not let daylight in.
- Whole floor in 3D: a "Whole floor" box shows the other rooms of the floor plan around
  the one being edited, with their electric light, luminaires and hover values.
- Doors are drawn brown on the plan and in 3D (green-grey when glazed).
- The report explains how light between rooms is calculated.
- New accuracy case TC19 (light between rooms).
- Sun and daylight over a year ("Over a year" under Sunlight, "Calculate the year"):
  hours of direct sun over the year and in winter on the workplane, every surface and each
  window. With an hourly weather file (EnergyPlus EPW, free for most cities), the
  illuminance in every hour: daylight autonomy, IES LM-83 sDA300/50% and ASE1000,250, the
  EN 17037 hourly method, and the BRE 209 annual and winter sunlight hours of the best
  window. Occupied hours and the target illuminance can be set. Runs in the background
  (about 1–2 s for an office) and updates by itself when the room changes. Plan, 3D, hover
  values and the report show the results. Weather files can also be dropped on the window.
- Direct sun on the room surfaces is now averaged over each patch, so sunlight and its
  reflected light change smoothly as the sun moves.
- Fixed: on a sunny moment, light from the sunlit ground could be capped too low.
- New accuracy cases TC20 (a year of daylight) and TC20b (reflected sun from the sky grid).
- Projects save as version 11 (version 10 for doors).

## [0.2.0] - 2026-12-20

The first public release. New since 0.1.0, which was not published on its own:

- CAD floor plans: import a DXF drawing, show it behind the plan with its layers, and take
  the room from it by clicking inside an outline or clicking its corners.
- The plan view zooms with the mouse wheel and pans with the middle button.
- Sunlight: choose a place, date, time, plan orientation and sky, and see the sun's light
  through windows and rooflights in lux on the plan, in 3D and in the PDF report.
- Floor plans: "Find windows" adds the windows drawn along the room's walls, and the
  drawing is shown on the floor in 3D and on the plan pages of the PDF report.
- Several rooms per project: add, copy, rename and remove rooms, each with its own
  luminaires, windows and settings. Rooms taken from the same floor plan are shown around
  the one being edited, and the PDF report covers every room. Project format version 7;
  older one-room projects still open.
- Sloped ceilings: one slope or pitched (with a ridge), drawn on the plan, used in every
  calculation and in 3D. Luminaires can sit on the ceiling and follow the slope; any set
  above the ceiling are placed at it.
- Window reveals and rooflight wells: a depth for each opening, which cuts the sky, ground
  and sun seen through it. New openings get 0.2 m; older projects keep none. Project format
  version 8.
- Outside obstructions: buildings and walls outside, drawn and dragged on the plan, shown
  in 3D and listed in the report. They hide the sky and the sun from windows and rooflights,
  and their faces reflect daylight and sunlight in. Project format version 9.

Also included, from 0.1.0:

- Imports any IES LM-63 (1986–2019) or EULUMDAT luminaire file, with polar curves and data.
- Rectangular, L-shaped and custom rooms with furniture; surface reflectances.
- Luminaire groups: arrays and individually placed luminaires, with snapping, alignment
  guides, multi-selection, rotation and arrange tools.
- Direct and reflected light (radiosity), with large luminaires handled accurately up close.
- Results: workplane, walls and ceiling, cylindrical illuminance, UGR glare, task areas
  with surroundings, extra calculation grids, and the EN 12464-1 check.
- Windows and rooflights: daylight factor under the CIE overcast or uniform sky, and the
  EN 17037 daylight check.
- 2D plan and 3D views in false colour, with hover read-outs and image export.
- PDF reports; undo/redo; projects saved as `.rglight` files.
- Accuracy checked against analytical test cases modelled on CIE 171:2006 (VALIDATION.md).

## [0.1.0] - 2026-12-20

The first release.

- Imports any IES LM-63 (1986–2019) or EULUMDAT luminaire file, with polar curves and data.
- Rectangular, L-shaped and custom rooms with furniture; surface reflectances.
- Luminaire groups: arrays and individually placed luminaires, with snapping, alignment
  guides, multi-selection, rotation and arrange tools.
- Direct and reflected light (radiosity), with large luminaires handled accurately up close.
- Results: workplane, walls and ceiling, cylindrical illuminance, UGR glare, task areas
  with surroundings, extra calculation grids, and the EN 12464-1 check.
- Windows and rooflights: daylight factor under the CIE overcast or uniform sky, and the
  EN 17037 daylight check.
- 2D plan and 3D views in false colour, with hover read-outs and image export.
- PDF reports; undo/redo; projects saved as `.rglight` files.
- Accuracy checked against analytical test cases modelled on CIE 171:2006 (VALIDATION.md).
- Windows x64 installer and ZIP; macOS (Apple Silicon) DMG; Linux x64 .deb and tar.gz.
  The macOS and Linux versions are built automatically but not yet tested by hand.
