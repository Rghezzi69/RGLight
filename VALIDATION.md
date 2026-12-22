# Validation

RGLight's calculation core is checked against test cases modelled on the
analytical part of **CIE 171:2006**, *Test cases to assess the accuracy of
lighting computer programs*. Each case builds a scene, calculates it with
RGLight and compares the result with a reference that does **not** use
RGLight's own code: a closed-form solution or a brute-force numerical
integration written out in the test.

The geometry and values were chosen for these tests. They follow the physics of
the CIE cases but are not copied from the CIE document (which is copyrighted),
so the numbers below are not the CIE tables. Checking against the published CIE
tables needs a copy of the document; the test file is set up so that those
values can be added as extra rows.

Run the checks, with the full comparison tables, with:

```sh
cargo test -p calc --test cie171 -- --nocapture
```

They also run with every `cargo test --workspace`, so a change that breaks the
accuracy fails the build.

## Results

Daylight values are daylight factors in per cent (outdoor horizontal
illuminance 100 lx).


| Case | What is checked | Reference | Points | Largest error | Pass limit |
|---|---|---|---|---|---|
| TC1 Point source | Direct illuminance from a source with a strongly varying intensity distribution, on horizontal, vertical and 45° planes, including points beside and above the source | E = I(θ)·cos ε / d² | 15 | < 0.001 % | 0.1 % |
| TC2 Area source | Direct illuminance close to a 1.2 × 0.6 m Lambertian panel (L = 2000 cd/m²): floor points 0.25–4 m below, and a wall 0.3 m from the panel | Closed-form configuration factor; brute-force integration (360 000 elements) for the wall | 19 | 0.98 % | 2 % |
| TC3 One reflecting surface | Light reflected once: only the floor reflects (ρ = 0.6), walls and ceiling black; reflected illuminance on the ceiling and three walls | Numerical integration of the floor's exitance (160 000 elements) | 6 | 0.04 % | 3 % |
| TC4 Inter-reflections | Closed 4 m cube with the same reflectance everywhere (ρ = 0, 0.2, 0.5, 0.8, 0.9) and an isotropic source inside | Flux balance: Ē reflected = ρΦ / ((1 − ρ)A), exact for any closed room | 5 + flux | 0.30 % | 1 % |
| TC5 Configuration factors | Factor from a floor point to a wall rectangle (perpendicular planes) | Independent strip integration | 4 | < 0.0001 % | 0.0001 % |
| TC6 Rooflight, unglazed | Sky component under a 2 × 1 m opening 3 m up, uniform and CIE overcast skies | Closed-form configuration factor (uniform sky); brute-force integration, 10⁶ elements (overcast) | 10 | 0.05 % | 1 % |
| TC7 Clear glass | Directional transmittance of a pane, n = 1.5: 0°, 45°, Brewster's angle, grazing | Textbook Fresnel reflectances | 4 | 0.002 % | 0.02 % |
| TC8 Rooflight, glazed | As TC6 with glass (τ 0.8 at normal incidence, falling off at oblique angles), CIE overcast sky | Brute-force integration | 5 | 0.05 % | 1 % |
| TC9 Window, unglazed | Sky and externally reflected (ground, ρ = 0.2) components through a 2 × 1.2 m window: floor points, and vertical planes facing the window at eye level, where the horizon crosses the window | Closed-form perpendicular and parallel configuration factors (uniform sky); brute-force integration (overcast) | 14 | 0.07 % | 1 % |
| TC10 Window, glazed | As TC9 with glass τ 0.7, CIE overcast sky, including points seeing the window at grazing angles | Brute-force integration | 5 | 0.33 % | 1 % |
| TC11 Internally reflected daylight | Daylight entering a window under a uniform sky, Φ = A·E(1 + ρg)/2, against the light falling on the room surfaces, and against the light absorbed plus the light leaving again through the window | Exact flux balance | 2 | 0.19 % | 2 % |
| TC12 Sun position | Declination at the June solstice, the yearly extremes of the equation of time, and the noon altitude at latitudes 60° N to 34° S | Obliquity of the ecliptic (Meeus); US Naval Observatory equation of time (−14.2 min, +16.4 min); 90° − \|φ − δ\| | 8 | 0.56 % (0.09 min) | 1 % |
| TC13 Sun through a rooflight | Direct sun through an unglazed 2 × 1 m rooflight, sun 60° high: the sunlit patch on the floor (inside, at its corners, just outside) and the flux reaching the floor | Geometry: the opening shifted by h / tan α, E = Edn·sin α; flux = Edn·sin α·A | 6 | < 0.001 % | 0.2 % |
| TC14 Sun through a glazed window | Direct sun through a 2 × 1.2 m window, τ 0.7 clear glass, sun 40° high: patch on the floor, a wall it cannot reach, a downward face, and the flux on the floor | Geometry and textbook Fresnel transmittance (n = 1.52); flux = Edn·τ(θ)·cos α·A | 8 | 0.007 % | 0.2 % |
| TC15 Window reveals | Sky and ground light through a 2 × 1.2 m window with a 0.3 m reveal, uniform and CIE overcast skies, on the floor and on vertical planes beside and in front of the window; sun at three positions, flux on the floor | Brute-force integration over the outer face of the opening, keeping only directions that also pass the inner face; for the sun, the overlap of the two faces projected along the sun's direction | 15 | 0.33 % | 1 % |
| TC16 Sloped ceilings | Closed rooms under a gable (pitched) and a mono-pitch ceiling, isotropic source: total surface area, flux received directly, average reflected illuminance (ρ = 0.5, 0.8); and the daylight factor under a rooflight set in the slope | Exact surface areas; flux balance as TC4; brute-force integration for the tilted rooflight | 14 | 0.22 % | 1 % |
| TC17 Obstructions outside | Buildings outside the window of TC9: a long block 8 m away and 10 m high, and a 15 m block to one side, under the uniform and CIE overcast skies, on the floor and on vertical planes; a block as bright as the sky (uniform sky, ground and block reflectance 1), which must disappear; and the block's shadow on the window with the sun 30° high | Brute-force integration with an independent ray–box test, faces of luminance ρ·E/π with E from half the sky (vertical sky illuminance integrated numerically) and half the ground; exact equality; geometry: the window lit above z = 5 − 6 tan 30° | 28 | 0.43 % | 1 % |
| TC18 Hours of sun | Hours with the sun up at five latitudes on solstices and equinoxes, counted every minute; on the equator at the equinox, the hours of sun at the reference point of a window facing east and one facing west, and of the east window behind a block 6 m away and 8 m high | Day length 2·acos(−tan φ tan δ)/15°; the sun rising due east and passing overhead gives exactly 6 h on each window; the block hides the sun until it is atan(6.7/6) high | 9 | 0.28 % | 0.5 % |
| TC19 Light between rooms | Two 4 × 4 × 3 m rooms joined by a 1 × 2.1 m door, a point source in one: light leaving through the door equals light arriving in the next room (ρ 0.2, 0.5, 0.8). Then two halves of an 8 × 4 m room joined by an opening the size of the whole wall, against the room calculated in one piece, on a 0.5 m grid at the workplane in each half | Flux balance; the undivided room with 7200 patches | 9 | 0.27 % (flux), 0.07 % (far half) | 1 % |
| TC20 A year of daylight | Hours with the sun up over a year and in winter (21 Sep–21 Mar) at the equator and 50° N, counted every 20 min; a window facing east on the equator; a sunny, a hazy and an overcast hour, built from daylight coefficients (the sky grid, the ground, the sun), at four points; daylight autonomy in a year with no sun | Sum of each day's length 2·acos(−tan φ tan δ)/15°; half of the year's sun; the full calculation of that moment under the same Perez sky; 100 % where every sampled hour of the full calculation reaches 300 lx, 0 where none does | 18 | 2.7 % | 3 % |
| TC20b Reflected sun from the sky grid | Every 10 minutes of 21 June at 50° N through a south window, the sun's reflected light interpolated from a grid on the sky (10° × 15°), against the full calculation of each moment | Full calculation under the same Perez sky | 297 | 2.3 % | 3 % |
| TC21 Shading and blinds | Sky and ground through a window with an overhang and fins at four points, both skies; sun on the floor from the south (30°, 40°) and the south-west; light on the outer face of a window; a window with closed blinds glowing evenly; one sunny and one overcast hour of a year with blinds, against the full calculation of that moment with the same blinds closed by the LM-83 rule | Brute force tracing each ray past the shading; the sunlit area 2 m·(1.3 m − 0.8 m·tan α)/tan α; (1 + ρ)·E/2 and cos θ; L·∫cos θ cos θw/d² dA; the full calculation | 25 | 0.44 % | 1 % |
| TC22 General skies | CIE standard general skies (ISO 15469) and the Perez all-weather sky: L/Lz for types 1 and 12 against the published examples; types 1, 7 and 12 and two Perez skies scaled to the outdoor illuminance, and their light on vertical planes facing three ways; the sky component through a rooflight and a window at five points, for type 12 and the two Perez skies, with the sun in front of the window | Published values (CIE S 011 examples as given by the colour library); a sum over 10⁶ directions of the sky; brute-force integration over the opening, 10⁶ elements | 37 | 0.45 % | 1 % |
| TC23 Daylight between rooms | Room B lit through a 2 × 2.4 m opening from room A, which has a window: the sky seen through the window and the opening at five points of B, for an open doorway under the CIE overcast sky and for a glazed window with internal glazing (τ 0.8) under a clear CIE sky; the sun 15° high through both, at five floor points in and out of its patch and as the flux on B's floor; then an 8 × 4 m room with a window cut in two by a fully open wall, against the room in one piece: daylight factors (CIE overcast) and lux at a sunny moment (Perez sky), ρ 0, 0.5 and 0.8 | Brute-force integration over the window, 10⁶ elements, keeping the rays that pass the opening; the sunlit area worked out by hand; the undivided room with 7200 patches | 28 | 0.22 % | 1 % |
| TC24 The year through a door | An 8 × 4 m room with a window cut in two by a fully open wall: the far half, which has no window, lit through the opening; three hours of the year (sunny, hazy and overcast, Perez sky) at five points, ρ 0, 0.5 and 0.8, and its floor's hours of sun over a year at 50° N | The room in one piece, each hour calculated in full, with 7200 patches; hours of sun of the room in one piece | 46 | 4.8 % | 5 % (reflected light within 1 %; the clear hour's direct sky through two openings in a row is where the sky grid's interpolation round the sun shows most) |

### Area sources: why it matters

TC2 also computes the same points with the panel treated as a single point
source, as many simple programs do. That model is wrong by **+395 %** directly
under the panel at 0.25 m, **+29 %** at 1 m, and **−4 % to +26 %** on the nearby
wall. RGLight uses the photometric data as a point source only beyond five
times the luminaire's luminous size. Nearer, it splits the luminous opening
(from the IES or EULUMDAT file) into cells no larger than a tenth of the
distance, which keeps the error under 1 %.

## Not covered yet

- **Obstructions, in full**: buildings outside are modelled (TC17) with a
  simplified face brightness: each face is lit by the unobstructed half of the
  sky and ground in front of it, so buildings do not shade the ground or each
  other's faces. Window reveals and rooflight wells block light (TC15) but do
  not reflect it.
- **Light between rooms, in full**: light that crosses two openings in a row without
  meeting a surface between them reaches the third room only once reflected. Wall and
  ceiling grids and glare leave out the direct light of the next room's luminaires
  through the opening. Over a year (TC24), light comes from the rooms next door
  only, not from rooms further away, and their blinds stay open.
- **A year, in full**: the sky in each hour is the Perez all-weather sky, interpolated
  between 217 points on the sky, which smooths the bright patch round a clear sun
  (TC20, up to 2.7 %). Blinds close window by window by the LM-83
  rule judged on the workplane, and pass light evenly when closed; they are not
  modelled as slats. Overhangs, fins and reveals do not reflect light. Sunlit faces of buildings outside are left out of the year.
  EN 17037's daylight hours are taken as the hours with the sun above the horizon.
- **Outdoor light for sunlight**: the outdoor illuminances for a clear, partly
  cloudy or overcast sky follow the IES daylight availability
  model with coefficients entered from memory: the sun's geometry is checked
  (TC12–TC14), the absolute outdoor levels are not.
- **Experimental cases** (measured rooms): these need the CIE measurement data.
- **Specular or partly specular surfaces**: RGLight treats every surface as
  perfectly diffuse (Lambertian), as most lighting software does.
- **Accuracy of the photometric files themselves**: RGLight reproduces what
  the file says; a file with a wrong distribution or luminous size gives wrong
  results near the luminaire.
- **UGR**: checked separately against hand calculations and the Guth position
  index tables (unit tests in `crates/calc/src/metrics.rs`), not against
  CIE 117/190 worked examples.
