//! Deliberately broken crate: rust-efficiency tests and `bench` compact its diagnostics.
//! The nested generic types imitate the path depth of Bevy/ECS-heavy code.

pub mod engine {
    pub mod ecs {
        pub mod entity {
            #[derive(Clone, Copy)]
            pub struct Entity(pub u64);
        }
        pub mod query {
            use std::marker::PhantomData;
            pub struct With<T>(PhantomData<T>);
            pub struct Without<T>(PhantomData<T>);
            pub struct Query<D, F = ()>(pub Vec<D>, PhantomData<F>);
            impl<D, F> Query<D, F> {
                pub fn iter(&self) -> std::slice::Iter<'_, D> {
                    self.0.iter()
                }
            }
        }
    }
    pub mod transform {
        pub mod components {
            #[derive(Clone, Copy, Default)]
            pub struct Transform {
                pub x: f32,
                pub y: f32,
            }
            #[derive(Clone, Copy, Default)]
            pub struct GlobalTransform(pub Transform);
        }
    }
    pub mod physics {
        pub mod dynamics {
            #[derive(Clone, Copy, Default)]
            pub struct LinearVelocity(pub f32, pub f32);
        }
    }
}

use engine::ecs::entity::Entity;
use engine::ecs::query::{Query, With, Without};
use engine::physics::dynamics::LinearVelocity;
use engine::transform::components::{GlobalTransform, Transform};

pub struct Player;
pub struct Enemy;

type MoverQuery<'a> = Query<
    (Entity, &'a Transform, Option<&'a LinearVelocity>),
    (With<Player>, Without<Enemy>),
>;
type GlobalQuery<'a> = Query<
    (Entity, &'a GlobalTransform, Option<&'a LinearVelocity>),
    (With<Player>, Without<Enemy>),
>;

pub fn move_players(players: MoverQuery<'_>) -> usize {
    players.iter().count()
}

// E0308 with long generic types.
pub fn schedule(global: GlobalQuery<'_>) -> usize {
    move_players(global)
}

// E0308 repeated at several call sites.
pub fn total(a: u32, b: u64) -> u32 {
    let first: u32 = b;
    let second: u32 = b + 1;
    let third: u32 = b * 2;
    a + first + second + third
}

// E0499: two mutable borrows.
pub fn borrow_twice(items: &mut Vec<String>) {
    let first = &mut items[0];
    let second = &mut items[1];
    first.push_str(second);
}

// E0277: missing trait impl.
pub fn print_player(player: Player) -> String {
    format!("{}", player)
}

// E0425: unresolved names.
pub fn unknown() -> u32 {
    undefined_value + another_missing
}

// Warnings: unused variables and an unused import.
use std::collections::HashMap;
pub fn noisy() {
    let a = 1;
    let b = 2;
    let c = 3;
    let d = 4;
    let e = 5;
}
