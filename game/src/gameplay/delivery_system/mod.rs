//! Delivery-job logic, independent of the Bevy presentation layer.

use bevy::math::Vec2;
use std::collections::HashMap;

pub const PAYMENT_PER_WORLD_UNIT: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeliveryLocationKind {
    #[default]
    Pickup,
    Dropoff,
}

impl DeliveryLocationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pickup => "pickup",
            Self::Dropoff => "dropoff",
        }
    }

    pub fn from_id(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dropoff" | "drop_off" | "delivery" => Self::Dropoff,
            _ => Self::Pickup,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pickup => "Pickup",
            Self::Dropoff => "Dropoff",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryLocation {
    pub id: String,
    pub name: String,
    pub kind: DeliveryLocationKind,
    pub pos: Vec2,
}

impl DeliveryLocation {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        kind: DeliveryLocationKind,
        pos: Vec2,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind,
            pos,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryJob {
    pub id: String,
    pub pickup: DeliveryLocation,
    pub dropoff: DeliveryLocation,
    pub distance: f32,
    pub payment: u32,
}

impl DeliveryJob {
    pub fn between(pickup: &DeliveryLocation, dropoff: &DeliveryLocation) -> Option<Self> {
        if pickup.kind != DeliveryLocationKind::Pickup
            || dropoff.kind != DeliveryLocationKind::Dropoff
            || pickup.id == dropoff.id
        {
            return None;
        }
        let distance = pickup.pos.distance(dropoff.pos);
        if !distance.is_finite() {
            return None;
        }
        Some(Self {
            id: format!("{}->{}", pickup.id, dropoff.id),
            pickup: pickup.clone(),
            dropoff: dropoff.clone(),
            distance,
            payment: (distance * PAYMENT_PER_WORLD_UNIT).round().max(1.0) as u32,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct DeliveryManager {
    locations: Vec<DeliveryLocation>,
    active_jobs: HashMap<u8, DeliveryJob>,
    total_earned: HashMap<u8, u64>,
}

impl DeliveryManager {
    pub fn set_locations(&mut self, locations: Vec<DeliveryLocation>) {
        self.locations = locations;
        self.active_jobs.retain(|_, job| {
            self.locations
                .iter()
                .any(|location| location.id == job.pickup.id)
                && self
                    .locations
                    .iter()
                    .any(|location| location.id == job.dropoff.id)
        });
    }

    pub fn locations(&self) -> &[DeliveryLocation] {
        &self.locations
    }

    pub fn offers_from(&self, pickup_id: &str) -> Vec<DeliveryJob> {
        let Some(pickup) = self
            .locations
            .iter()
            .find(|location| location.id == pickup_id)
        else {
            return Vec::new();
        };
        if pickup.kind != DeliveryLocationKind::Pickup {
            return Vec::new();
        }
        self.locations
            .iter()
            .filter_map(|dropoff| DeliveryJob::between(pickup, dropoff))
            .collect()
    }

    pub fn accept(&mut self, player: u8, job_id: &str) -> Result<DeliveryJob, String> {
        if self.active_jobs.contains_key(&player) {
            return Err("Player already has an active delivery.".to_string());
        }
        let job = self
            .locations
            .iter()
            .filter(|location| location.kind == DeliveryLocationKind::Pickup)
            .flat_map(|pickup| self.offers_from(&pickup.id))
            .find(|job| job.id == job_id)
            .ok_or_else(|| "That delivery offer is no longer available.".to_string())?;
        self.active_jobs.insert(player, job.clone());
        Ok(job)
    }

    pub fn active_job(&self, player: u8) -> Option<&DeliveryJob> {
        self.active_jobs.get(&player)
    }

    pub fn complete(&mut self, player: u8, location_id: &str) -> Result<DeliveryJob, String> {
        let job = self
            .active_jobs
            .get(&player)
            .ok_or_else(|| "Player has no active delivery.".to_string())?;
        if job.dropoff.id != location_id {
            return Err("This is not the active delivery's dropoff.".to_string());
        }
        let job = self
            .active_jobs
            .remove(&player)
            .expect("active job was checked above");
        *self.total_earned.entry(player).or_default() += u64::from(job.payment);
        Ok(job)
    }

    pub fn total_earned(&self, player: u8) -> u64 {
        self.total_earned.get(&player).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn location(id: &str, name: &str, kind: DeliveryLocationKind, x: f32) -> DeliveryLocation {
        DeliveryLocation::new(id, name, kind, Vec2::new(x, 0.0))
    }

    #[test]
    fn offers_are_generated_for_each_other_dropoff_by_distance() {
        let pickup = location("yard", "Yard", DeliveryLocationKind::Pickup, 0.0);
        let near = location("shop", "Shop", DeliveryLocationKind::Dropoff, 100.0);
        let far = location("farm", "Farm", DeliveryLocationKind::Dropoff, 500.0);
        let mut manager = DeliveryManager::default();
        manager.set_locations(vec![
            pickup,
            near.clone(),
            far.clone(),
            location("other", "Other pickup", DeliveryLocationKind::Pickup, 20.0),
        ]);

        let offers = manager.offers_from("yard");
        assert_eq!(offers.len(), 2);
        assert_eq!(offers[0].dropoff, near);
        assert_eq!(offers[0].payment, 10);
        assert_eq!(offers[1].dropoff, far);
        assert_eq!(offers[1].payment, 50);
    }

    #[test]
    fn jobs_cannot_be_accepted_twice_and_pay_only_at_their_dropoff() {
        let mut manager = DeliveryManager::default();
        manager.set_locations(vec![
            location("yard", "Yard", DeliveryLocationKind::Pickup, 0.0),
            location("shop", "Shop", DeliveryLocationKind::Dropoff, 100.0),
        ]);
        let offer = manager.offers_from("yard").remove(0);
        manager.accept(0, &offer.id).expect("accepts offer");
        assert!(manager.accept(0, &offer.id).is_err());
        assert!(manager.complete(0, "yard").is_err());
        let completed = manager
            .complete(0, "shop")
            .expect("right dropoff completes");
        assert_eq!(completed.payment, 10);
        assert_eq!(manager.total_earned(0), 10);
        assert!(manager.active_job(0).is_none());
    }

    #[test]
    fn offers_from_dropoffs_are_empty_and_map_edits_cancel_invalid_jobs() {
        let mut manager = DeliveryManager::default();
        let pickup = location("yard", "Yard", DeliveryLocationKind::Pickup, 0.0);
        let dropoff = location("shop", "Shop", DeliveryLocationKind::Dropoff, 100.0);
        manager.set_locations(vec![pickup.clone(), dropoff]);
        assert!(manager.offers_from("shop").is_empty());
        manager.accept(0, "yard->shop").expect("accepts offer");
        manager.set_locations(vec![pickup]);
        assert!(manager.active_job(0).is_none());
    }
}
