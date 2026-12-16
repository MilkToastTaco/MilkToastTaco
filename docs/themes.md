# Universal UI Themes

The Launcher and Game3D share user-installed XML themes. In the Launcher,
open **Themes** beside the profile button to choose the built-in **Default
Dark** appearance or an installed theme. The Launcher changes immediately;
Game3D uses the same selection the next time it starts.

On Windows, install theme files directly in:

```text
%APPDATA%\MilkToastTaco\themes\
```

Choose **Open themes folder** from the Themes window to open this location.
After adding, removing, or editing a file, choose **Refresh** to rescan it.
Theme files are local user data and are not overwritten by the game. The
selected theme is saved in `%APPDATA%\MilkToastTaco\theme_settings.xml`.

Each theme is one `.xml` file with a `<Theme>` root. The file name (without
`.xml`) is its selection ID; `default.xml` is reserved for the built-in
theme. Colors accept `#RRGGBB` or `#RRGGBBAA`, where the optional final byte
sets alpha. The `<Colors>` and `<Style>` elements and their attributes are
optional; omitted values use theme defaults. Layout values are limited to
0–32 to keep malformed themes from creating unusable controls.
The optional `dark` root attribute accepts `true` or `false` and chooses the
base egui mode.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<Theme
    name="Milk Green"
    author="Theme author"
    version="1.0"
    dark="true"
    description="Dark theme with a lime accent">
    <Colors
        accent="#DBFF90"
        background="#121412"
        panel="#181C18"
        widget="#242A24"
        widgetHovered="#303A2A"
        widgetActive="#DBFF9040"
        text="#E6F0DC"
        textWeak="#A0AF96"
        stroke="#465541"
        selection="#DBFF9040"
        hyperlink="#DBFF90"
        error="#FF6B6B"
        warning="#FFB347"
        success="#90EE90" />
    <Style
        cornerRadius="6"
        windowRounding="8"
        itemSpacingX="8"
        itemSpacingY="6" />
</Theme>
```

Available color attributes are `accent`, `background`, `panel`, `widget`,
`widgetHovered`, `widgetActive`, `text`, `textWeak`, `stroke`, `selection`,
`hyperlink`, `error`, `warning`, and `success`. Available style attributes
are `cornerRadius`, `windowRounding`, `itemSpacingX`, and `itemSpacingY`.
egui has global error and warning colors but no global success color, so
`success` remains available to UI-specific status elements rather than
recoloring custom game HUD elements.
Malformed or oversized theme files are skipped with a warning in the Themes
window rather than preventing either application from starting.

Themes style egui windows, panels, controls, text, and spacing. Custom-painted
HUD readouts, radial-menu segments, and other intentionally color-coded game
elements keep their authored colors so their meaning and contrast remain
intact.
