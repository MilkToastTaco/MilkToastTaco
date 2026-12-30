# Game3D Openable Objects

Game3D's world-interaction system supports model parts that rotate like a
hinged door. It can also be used for cupboards, vehicle doors, boots and other
moving parts without writing a separate interaction system for each item.

## Player controls

Aim at the openable part itself, then hold **Right Mouse Button** and drag
left or right. The part follows the drag while camera look remains still.
Releasing the button ends the interaction. The rest of the model, such as a
separate doorframe, does not rotate.

## Item setup

Add the openable metadata to an item in `data/items.xml`:

```xml
<placement_model>3D/misc/example.glb</placement_model>
<holdable>false</holdable>
<openable_node>door</openable_node>
<openable_rotation_axis>y</openable_rotation_axis>
<openable_min_angle_degrees>-90</openable_min_angle_degrees>
<openable_max_angle_degrees>90</openable_max_angle_degrees>
<openable_drag_degrees_per_pixel>0.5</openable_drag_degrees_per_pixel>
```

The named node is resolved within the placed model hierarchy. Aim targeting
uses that node's rendered mesh bounds, so only the configured part starts the
interaction. Its local transform origin must be positioned at the hinge.
Rotation is applied around the configured local `x`, `y` or `z` axis; limits
are clamped to the configured angle range. The drag sensitivity is expressed
in degrees per horizontal mouse pixel.

Incomplete or invalid metadata disables openable interaction for that item
and logs a warning. An openable item should opt out of right-click pickup with
`<holdable>false</holdable>`; its normal nearby Radial Menu pickup option
remains available.

Placed open angles are saved and restored with the world. Older saves without
an open-angle value load the item in its default closed position.

## Current item

The Wooden Door costs $800 in the Game3D Shop. Its `door` node rotates around
the local Y axis between -90 and +90 degrees; the sibling `doorframe` remains
stationary.
