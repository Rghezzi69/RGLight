# Roadmap

Each step is implemented from published standards and literature, never from
another product's code or assets.

1. ~~Inter-reflections in rectangular rooms~~ (done in 0.1: radiosity, exact form factors, energy-balance tests). Rooms of any outline (L-shaped, custom) and box furniture with shadows are done. Analytical accuracy checks modelled on CIE 171:2006 are done (VALIDATION.md: point and area sources, one-bounce reflection, inter-reflection flux balance, configuration factors), with near-field subdivision of large luminaires. Windows and rooflights with the CIE-style daylight cases (TC6–TC11) are done. Next: sloped ceilings, window reveals and outside obstructions, and the published CIE 171 tables once a copy of the document is available.
2. ~~Project file~~ (done in 0.1: `.rglight` JSON with embedded photometry). Next: several layouts and rooms per project.
3. ~~3D view~~ (done in 0.1: wgpu orbit view, false colour or brightness, automatic cut-away). Hover read-out (E, direct/reflected, luminance) and PNG export done. Next: edges/labels, higher-resolution export.
4. **More calc objects**: vertical and inclined grids, point lists, cylindrical illuminance, UGR (CIE 117 / EN 12464-1), luminance.
5. **Geometry import**: DXF, OBJ, glTF, IFC (open formats first; DWG only via a licensed SDK).
6. ~~Daylight~~ (done: windows and rooflights, daylight factor under the CIE overcast and uniform skies, ground-reflected and inter-reflected daylight, EN 17037 daylight provision check, daylight pages in the report). Next: CIE standard general skies (ISO 15469), sun position and sunlight, outside obstructions, window reveals, daylight autonomy over a year.
7. **Outdoor and roadway**: EN 13201 / IES RP-8 grids, luminance, TI, BUG rating.
8. ~~Reports~~ (done in 0.1: PDF export with cover, project data, luminaire schedule, vector plan, result tables, EN 12464-1 check, luminaire data sheets and notes). Next: 3D image in the report, company logo and project details (client, designer), choice of sections, wall elevations.
9. **More photometry**: IES TM-33 / ANSI/IES LM-75 XML, CIBSE TM14 (`.cib`), TILT corrections, verified Type A/B orientation.

- ✅ Flexible luminaire placement (groups: arrays and individual luminaires, mixed types, dimming). Project format version 2; version 1 files convert on open. Snapping (step 1 cm–1 m, alignment guides to luminaires, room corners/centre, desk and task-area centres; Alt for free placement), wall distances while placing/dragging, and Arrange tools (row, column, space evenly, centre in room, copy with offset) are done. Multi-selection is done (click, Ctrl/Shift+click, box drag; move together with snapping, arrow nudges, rotate, arrange, duplicate, delete, Ctrl+A). Luminaire symbols drawn to scale from the luminous opening, a turn per luminaire (project format version 3; older files load with no turn), and moving luminaires between groups are done. Next: physical luminaire outlines (TM-33 / LDT dimensions) and per-luminaire mounting height.
- ✅ More results: wall/ceiling grids, cylindrical illuminance, point UGR survey (CIE 117), EN 12464-1 checks (task table entered by hand — verify against the standard). Next: tabular UGR (CIE 190) from photometry, user-defined calculation grids and observers, UGR map on the plan.
- ✅ Undo/redo (snapshot history of the whole project, 200 steps, unsaved-changes marker). Save / Don't save / Cancel prompt before closing the window, File → Exit, New, Open or dropping a project with unsaved changes.
- ✅ User-defined task areas (with surrounding band) and calculation grids; the EN 12464-1 check uses task areas when present. Next: background area (3 m band), per-area UGR observers, grids on arbitrary planes.
