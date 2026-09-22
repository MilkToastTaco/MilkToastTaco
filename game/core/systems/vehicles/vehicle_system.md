# Milk Toast Taco Vehicle System:

### Sub Systems:
- `vehicle_controller.py` - Takes user input and controls the car (Throttle, Brake, Clutch, Steering, Gears, etc). Talks to other vehicle sub systems.
- `vehicle_system.py` - The core system that updates all vehicle entities, coordinates sub-systems, and manages the vehicle lifecycle.
- `vehicle.py` - Defines the base Vehicle entity and its core attributes (ID, owner, basic state).
- `vehicle_physics.py` - Handles the rigid body physics of the vehicle (mass, inertia, aerodynamics, forces).
- `vehicle_damage.py` - Tracks vehicle health, manages part damage accumulation, and calculates overall vehicle condition.
- `vehicle_engine.py` - Manages the vehicle engine. Simulates Displacment, cylinders, configuration, aspiration, idle RPM, redline RPM, torque curve, engine braking, throttle response, turbo, temprature, oil pressure, coolant temp, fuel consumption, etc.
- `vehicle_transmission.py` - Manages the vehicle transmission. Simulates type (Automatic/Manual/CVT/Sequential), gears, reverse, neutral, final drive, shift time, shift logic, clutch, torque converter, gear temprature, wear, etc.
- `vehicle_drivetrain.py` - Manages the vehicle drivetrain. FWD, RWD, 4WD, AWD, 6x4, 6x6, 8x8, Electric, Hybrid, Mechanical, Hydraulic, etc.
- `vehicle_differential.py` - Manages vehicle differentials. diffrent types (open, locked, limited slip, locking threshold, torque bias ratio), 
- `vehicle_wheels.py` - Manages vehicle wheels. Radius, position, width, etc.
- `vehicle_tires.py` - Manages vehicle tires. diffrent types (road tire, all-terrain, mud terrain, sand, snow, rock, off-road, semi slick), diffrent tires with diffrent properties (EG. longitudinal grip, lateral grip, rolling resistance, wet grip, snow grip, mud grip, temperature, pressure, wear)
- `vehicle_suspension.py` - Manages vehicle suspension. spring, damper, bump stop, rebound stop, travel, ride height, anti roll bar, geometry. diffrent types (double wishbone, macpherson strut, solid axle, leaf spring, air suspension, hydraulic.) For trucks, front axle, rear axle, bogie, tridem, etc.
- `vehicle_steering.py` - Manages vehicle steering. Steering input (from vehicle_controller), steering ratio, steering rack, ackermann geometry, wheel angles, etc.
- `vehicle_brakes.py` - Manages vehicle brakes. per wheel!. pedal input, ABS, brake bias, brake temp, brake wear, parking brake, individual wheel torque.
- `vehicle_fuel.py` - Manages vehicle fuel. fuel tank capacity, current amount, fuel type, consumption, tank damage, fuel pump, fuel starvation.
- `vehicle_electrical.py` - Manages vehicle electrics. Battery, alternator, starter, ECU, lights, indicators, horn, radio, whinch, trailer electrics, etc.

# Notes:
- a vehicle is a ECS entity composed of many components (EG. Transform, Vehicle physics, engine, drivetrain, damage, etc)
- Every component of a vehicle has a damage value from 0-100. All the parts damages combined calcuates vehicle current damage. Diffrent items have more 'weight'. A blown engine will severly drop vehicle damage, but a busted fender will much less.
- vehicle system commuicates through the existing event bus.
- each vehicle has a specific entity ID, so the system can support potentially hundreds of vehicles simulated at a time.
- everything should be `data/` driven. Fuel types? XML. Vehicles? XML. Vehicle Parts? XML. Diffrent Engines, there displacement, torque, etc? XML. (Can also be CSV where it suits better :D)
- Though parts should not be under there perents data? So instead of `data/vehicles/volvofh1/parts/volvofh1_engine.xml` it should be under its own `data/vehicle_parts/volvo/engines/volvofh1_engine.xml` or somthing. Then multible vehicles can share parts.
- IMPLEMENTED (v1 parts): `data/vehicle_parts/<manufacturer>/<Part>.xml` (e.g. `volvo/D13B.xml`, aftermarket `torqueworks/TW9X.xml`), one `<part>` per file, any of the 11 subsystem types; vehicles reference via `part="manufacturer/id"` with inline-override support (see `docs/vehicle_parts.md`). Flat per-manufacturer folders in v1 (no `engines/` sub-tier yet — add it when the catalog grows).