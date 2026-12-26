//! The mods' rules' fields: an actor's life component, actor links and the records a hit's source is read from
//! (build e0f3ccfa; docs/dev/reference/actors.md has how each was found).

use crate::mem::Field;

// ---- an actor's life component, as this build lays it out (the event query QueryActorLife reads the first two) ----

/// An object's class: its first word, its vtable (a life component's is `Location::rules_lifeVtable`, Hero's and
/// the others').
pub const VTABLE: Field<u64> = Field::new(0);

/// A life component's pointer to its life's parameter; the life is the int at +8 of it ([`PARAM_VALUE`]).
pub const LIFE_CURRENT: Field<u64> = Field::new(0x1c10);
/// The same for the maximum.
pub const LIFE_MAX: Field<u64> = Field::new(0x1c18);
/// A life parameter's value: the int at +8 of the parameter.
pub const PARAM_VALUE: Field<i32> = Field::new(8);
/// How far into a parameter its value is (the address the damage's write stores to is the parameter's + this).
pub const PARAM_VALUE_AT: u64 = 8;
/// The component's actor resource record; its name is inline at +0x58 of it ([`RESOURCE_NAME_AT`], "Player").
pub const LIFE_RESOURCE: Field<u64> = Field::new(0x10);
/// Bit 0: this frame's hit came from Hero. Set before the damage's write; the apply copies it to +0x18b8 after the
/// write, which QueryGetLastInternalDamageIsDamagedFromPlayer reads.
pub const LIFE_FROM_PLAYER: Field<u8> = Field::new(0x1370);
/// The resource record's name, inline.
pub const RESOURCE_NAME_AT: u64 = 0x58;
/// An actor type's name as read, its NUL included.
pub const TYPE_NAME_CAP: usize = 64;
/// The external damage calculator's last attacker: an actor hero (below), this frame's hit's at the damage's write
/// (filled before it, copied away after).
pub const LIFE_ATTACKER_AT: u64 = 0x238;
/// A life component's actor (whose components are at +0x270, as [`ACTOR_COMPONENTS`]).
pub const LIFE_ACTOR: Field<u64> = Field::new(0x18);
/// Hero's life component's resource is named so (host/hos_main.c's `hos_game_is_player` reads the same).
pub const PLAYER_NAME: &str = "Player";

// ---- an actor hero, as the game keeps one ({ class, handle, id }) ----
// Its handle object is the actor's own (+0x1b0 of it), whose +0x40 is the actor and +0x48 its id. The game tests one
// with no lock on its own job threads: an id, the handle's the same, an actor there, and that actor not being deleted.

/// A connection's handle object.
pub const CONNECTION_HANDLE: Field<u64> = Field::new(0x08);
/// A connection's id (all ones: empty).
pub const CONNECTION_ID: Field<u32> = Field::new(0x10);
/// A handle's actor.
pub const HANDLE_ACTOR: Field<u64> = Field::new(0x40);
/// A handle's id: the hero names the actor only while it is the hero's.
pub const HANDLE_ID: Field<u32> = Field::new(0x48);
/// An actor's state: 7 to 11 while it is being deleted ([`ACTOR_DELETING`]).
pub const ACTOR_STATE: Field<u32> = Field::new(0x2c);
/// The actor states of one being deleted.
pub const ACTOR_DELETING: core::ops::RangeInclusive<u32> = 7..=11;
/// A number the game gives each actor as it is made, never reused.
pub const ACTOR_SERIAL: Field<u32> = Field::new(0x458);
/// An actor's creator: a connection (QueryActorGetCreatorHero reads it); often empty.
pub const ACTOR_CREATOR_AT: u64 = 0x438;
/// Of the Shootable component: the actor that threw or shot it (a connection).
pub const SHOOTABLE_CREATOR_AT: u64 = 0x70;

// ---- an actor's records its type is read from ----

/// An actor's components (also layout::actors).
pub const ACTOR_COMPONENTS: Field<u64> = Field::new(0x270);
/// Of the components: the life component (also layout::actors).
pub const COMPONENTS_LIFE: Field<u64> = Field::new(0x2b8);
/// Of the components: the Shootable component (also layout::actors).
pub const COMPONENTS_SHOOTABLE: Field<u64> = Field::new(0x3d0);
/// An actor's actor file's name: a pointer to the text, "Obj_Pot_A_01" (also layout::actors).
pub const ACTOR_FILE: Field<u64> = Field::new(0x260);

/// A table of scale rules holds at most this many.
pub const SCALE_RULES_MAX: usize = 1024;
/// A ruled hit or maximum is held to this before it is made a whole number (2^40: far past any life).
pub const RULED_MAX: f64 = 1_099_511_627_776.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_life_and_its_maximum_are_neighbours() {
        assert_eq!(LIFE_MAX.offset() - LIFE_CURRENT.offset(), 8);
        assert_eq!(PARAM_VALUE.offset(), PARAM_VALUE_AT);
        assert!(ACTOR_DELETING.contains(&7) && ACTOR_DELETING.contains(&11) && !ACTOR_DELETING.contains(&12));
    }
}
