//! Applies saved screen-space ambient occlusion settings to the follow camera.

use bevy::pbr::{ScreenSpaceAmbientOcclusion, ScreenSpaceAmbientOcclusionQualityLevel};
use bevy::prelude::*;

use crate::{
    configuration::{AmbientOcclusionQuality, GameConfiguration},
    player::FollowCamera,
};

pub(crate) struct AmbientOcclusionPlugin;

impl Plugin for AmbientOcclusionPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, apply_ambient_occlusion_settings);
    }
}

fn apply_ambient_occlusion_settings(
    configuration: Res<GameConfiguration>,
    mut commands: Commands,
    mut cameras: Query<
        (Entity, &mut Msaa, Option<&mut ScreenSpaceAmbientOcclusion>),
        With<FollowCamera>,
    >,
) {
    for (entity, mut msaa, ambient_occlusion) in &mut cameras {
        if configuration.ambient_occlusion_enabled {
            // Bevy's screen-space ambient occlusion requires MSAA to be disabled.
            if *msaa != Msaa::Off {
                *msaa = Msaa::Off;
            }
            let settings = ScreenSpaceAmbientOcclusion {
                quality_level: quality_level(configuration.ambient_occlusion_quality),
                constant_object_thickness: configuration.ambient_occlusion_thickness,
            };
            if let Some(mut ambient_occlusion) = ambient_occlusion {
                if *ambient_occlusion != settings {
                    *ambient_occlusion = settings;
                }
            } else {
                commands.entity(entity).insert(settings);
            }
        } else {
            if ambient_occlusion.is_some() {
                commands
                    .entity(entity)
                    .remove::<ScreenSpaceAmbientOcclusion>();
            }
            if *msaa != Msaa::default() {
                *msaa = Msaa::default();
            }
        }
    }
}

fn quality_level(quality: AmbientOcclusionQuality) -> ScreenSpaceAmbientOcclusionQualityLevel {
    match quality {
        AmbientOcclusionQuality::Low => ScreenSpaceAmbientOcclusionQualityLevel::Low,
        AmbientOcclusionQuality::Medium => ScreenSpaceAmbientOcclusionQualityLevel::Medium,
        AmbientOcclusionQuality::High => ScreenSpaceAmbientOcclusionQualityLevel::High,
        AmbientOcclusionQuality::Ultra => ScreenSpaceAmbientOcclusionQualityLevel::Ultra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_enable_ambient_occlusion_and_restore_default_msaa_when_disabled() {
        let mut app = App::new();
        app.insert_resource(GameConfiguration::default())
            .add_systems(Update, apply_ambient_occlusion_settings);
        let camera = app
            .world_mut()
            .spawn((FollowCamera, Camera3d::default(), Msaa::default()))
            .id();

        app.update();
        assert_eq!(*app.world().get::<Msaa>(camera).unwrap(), Msaa::Off);
        let ambient_occlusion = app
            .world()
            .get::<ScreenSpaceAmbientOcclusion>(camera)
            .unwrap();
        assert_eq!(
            ambient_occlusion.quality_level,
            ScreenSpaceAmbientOcclusionQualityLevel::Medium
        );
        assert_eq!(ambient_occlusion.constant_object_thickness, 0.25);

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .ambient_occlusion_enabled = false;
        app.update();
        assert!(
            app.world()
                .get::<ScreenSpaceAmbientOcclusion>(camera)
                .is_none()
        );
        assert_eq!(*app.world().get::<Msaa>(camera).unwrap(), Msaa::default());
    }

    #[test]
    fn settings_update_quality_and_thickness_without_replacing_the_camera() {
        let mut app = App::new();
        app.insert_resource(GameConfiguration::default())
            .add_systems(Update, apply_ambient_occlusion_settings);
        let camera = app
            .world_mut()
            .spawn((FollowCamera, Camera3d::default(), Msaa::default()))
            .id();
        app.update();

        {
            let mut configuration = app.world_mut().resource_mut::<GameConfiguration>();
            configuration.ambient_occlusion_quality = AmbientOcclusionQuality::Ultra;
            configuration.ambient_occlusion_thickness = 1.5;
        }
        app.update();

        let ambient_occlusion = app
            .world()
            .get::<ScreenSpaceAmbientOcclusion>(camera)
            .unwrap();
        assert_eq!(
            ambient_occlusion.quality_level,
            ScreenSpaceAmbientOcclusionQualityLevel::Ultra
        );
        assert_eq!(ambient_occlusion.constant_object_thickness, 1.5);
    }
}
