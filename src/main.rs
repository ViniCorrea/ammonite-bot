use artifactsmmo_bot::client::HttpGameClient;
use artifactsmmo_bot::repl;

const API_BASE_URL: &str = "https://api.artifactsmmo.com";

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    let token = std::env::var("ARTIFACTSMMO_TOKEN").expect("ARTIFACTSMMO_TOKEN environment variable not set");
    let character_name = std::env::var("ARTIFACTSMMO_CHARACTER").expect("ARTIFACTSMMO_CHARACTER environment variable not set");
    let client = HttpGameClient::new(API_BASE_URL, token);

    repl::run(&client, &character_name).await;
}