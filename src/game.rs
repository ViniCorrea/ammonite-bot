use chrono::TimeDelta;

use crate::{client::{ActionClient, GameError}, models::{Character, Cooldown}};


fn ceil_to_seconds(delta: TimeDelta) -> u64 {
    let seconds = delta.num_seconds();
    if delta.num_milliseconds() % 1000 > 0 {
        (seconds + 1) as u64
    } else {
        seconds as u64
    }
}

pub async fn wait_for_cooldown(cooldown: &Cooldown) {
    let expiration: chrono::DateTime<chrono::Utc> = cooldown.expiration.parse().expect("API deveria sempre mandar um timestamp válido");
    let remaining = expiration - chrono::Utc::now();

    if remaining > chrono::Duration::zero() {
        let remaining_std = std::time::Duration::from_secs(ceil_to_seconds(remaining));
        tokio::time::sleep(remaining_std).await;
    }
}

pub async fn status<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    client.get_character(name).await
}

pub async fn move_to<C: ActionClient>(client: &C, name: &str, x: i32, y: i32) -> Result<Character, GameError> {
    let move_data = client.move_character(name, x, y).await?;
    wait_for_cooldown(&move_data.cooldown).await;
    Ok(move_data.character)
}

pub async fn gather<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    let gather_data = client.gather(name).await?;
    wait_for_cooldown(&gather_data.cooldown).await;
    Ok(gather_data.character)
}