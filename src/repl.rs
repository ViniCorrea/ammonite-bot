use crate::client::ActionClient;
use crate::world::knowledge::Knowledge;

// Um enum é um "tipo soma": um valor que é EXATAMENTE UMA das variantes abaixo.
// Cada variante é um rótulo distinto; algumas carregam dados, outras não.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Status,                  // variante "unit": só o rótulo, sem dados
    Move { x: i32, y: i32 }, // variante "struct-like": carrega duas coordenadas
    Gather,                  // unit
    Quit,                    // unit
    Auto { cycles: Option<usize> }, // roda o plano fixo N vezes (ou p/ sempre se None)
    Where { code: String }, // imprime os tiles de um recurso (demo do conhecimento de mundo)
}

fn parse_command(input: &str) -> Result<Command, String> {
    // split_whitespace() quebra em palavras (por qualquer espaço), devolvendo um
    // iterador de &str — cada palavra é uma FATIA que aponta pra dentro de `input`,
    // sem copiar texto. collect() junta essas fatias num Vec.
    let parts: Vec<&str> = input.trim().split_whitespace().collect();

    // as_slice() dá um &[&str] pra casar padrões sobre a fatia inteira.
    match parts.as_slice() {
        // fatia com exatamente 1 elemento igual a "status"
        ["status"] => Ok(Command::Status),
        // exatamente 3 elementos: "move" + duas palavras amarradas a x_str/y_str
        ["move", x_str, y_str] => {
            // parse::<i32>() devolve Result; map_err troca o erro pela nossa
            // mensagem; ? retorna cedo com Err se a conversão falhar.
            let x = x_str.parse::<i32>().map_err(|_| format!("Invalid x coordinate: {}", x_str))?;
            let y = y_str.parse::<i32>().map_err(|_| format!("Invalid y coordinate: {}", y_str))?;
            Ok(Command::Move { x, y })
        }
        ["gather"] => Ok(Command::Gather),
        // padrão "ou": casa ["quit"] OU ["exit"]
        ["quit"] | ["exit"] => Ok(Command::Quit),
        ["auto"] => Ok(Command::Auto { cycles: None }),
        ["auto", n] => {
            let cycles = n
                .parse::<usize>()
                .map_err(|_| format!("Invalid cycle count: {}", n))?;
            Ok(Command::Auto { cycles: Some(cycles) })
        }
        ["where", code] => Ok(Command::Where { code: code.to_string() }),
        // qualquer outra coisa (inclui a lista vazia []) cai aqui
        _ => Err(format!("Unknown command: {}", input)),
    }
}

pub async fn run<C: ActionClient>(client: &C, character_name: &str, knowledge: &Knowledge) {
    use std::io::{self, Write};

    loop {
        print!("> ");
        io::stdout().flush().unwrap(); // força o prompt a aparecer antes do input

        let mut input = String::new();
        let bytes_read = io::stdin().read_line(&mut input).unwrap();
        if bytes_read == 0 {
            // EOF (Ctrl+D): a entrada acabou, encerra o loop
            break;
        }

        match parse_command(&input) {
            Ok(Command::Status) => {
                match crate::game::status(client, character_name).await {
                    Ok(character) => println!("Character status: {:?}", character),
                    Err(e) => eprintln!("Error fetching status: {}", e),
                }
            }
            Ok(Command::Move { x, y }) => {
                match crate::game::move_to(client, character_name, x, y).await {
                    Ok(character) => println!("Moved to ({}, {}): {:?}", x, y, character),
                    Err(e) => eprintln!("Error moving: {}", e),
                }
            }
            Ok(Command::Gather) => {
                match crate::game::gather(client, character_name).await {
                    Ok(character) => println!("Gathered resources: {:?}", character),
                    Err(e) => eprintln!("Error gathering: {}", e),
                }
            }
            Ok(Command::Auto { cycles }) => {
                let plan = crate::brain::executor::fixed_gather_plan();
                // Some(n) → n ciclos e volta ao prompt; None → joga até um erro fatal.
                let result = match cycles {
                    Some(n) => {
                        crate::brain::executor::run_cycles(client, character_name, &plan, n).await
                    }
                    None => crate::brain::executor::run_forever(client, character_name, &plan).await,
                };
                match result {
                    Ok(character) => println!("Auto finished: {:?}", character),
                    Err(e) => eprintln!("Auto stopped: {}", e),
                }
            }
            Ok(Command::Where { code }) => {
                let tiles = knowledge.resource_tiles(&code);
                if tiles.is_empty() {
                    println!("{}: nenhum tile conhecido", code);
                } else {
                    // PERF: monta uma String só pra imprimir; cold path (comando manual).
                    let coords: Vec<String> = tiles.iter().map(|(x, y)| format!("({},{})", x, y)).collect();
                    println!("{}: {}", code, coords.join(", "));
                }
            }
            Ok(Command::Quit) => {
                println!("Exiting...");
                break;
            }
            Err(err_msg) => {
                eprintln!("{}", err_msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_command() {
        assert_eq!(parse_command("status"), Ok(Command::Status));
    }

    #[test]
    fn parses_move_command_with_valid_coordinates() {
        assert_eq!(parse_command("move 3 -2"), Ok(Command::Move { x: 3, y: -2 }));
    }

    #[test]
    fn rejects_move_with_non_numeric_coordinate() {
        assert!(parse_command("move abc 2").is_err());
    }

    #[test]
    fn rejects_move_with_missing_coordinate() {
        assert!(parse_command("move 3").is_err());
    }

    #[test]
    fn parses_gather_command() {
        assert_eq!(parse_command("gather"), Ok(Command::Gather));
    }

    #[test]
    fn parses_quit_and_exit_as_the_same_command() {
        assert_eq!(parse_command("quit"), Ok(Command::Quit));
        assert_eq!(parse_command("exit"), Ok(Command::Quit));
    }

    #[test]
    fn rejects_unknown_command() {
        assert!(parse_command("fly").is_err());
    }

    #[test]
    fn rejects_empty_command() {
        assert!(parse_command("").is_err());
    }

    #[test]
    fn parses_auto_without_count() {
        assert_eq!(parse_command("auto"), Ok(Command::Auto { cycles: None }));
    }

    #[test]
    fn parses_auto_with_count() {
        assert_eq!(parse_command("auto 5"), Ok(Command::Auto { cycles: Some(5) }));
    }

    #[test]
    fn rejects_auto_with_non_numeric_count() {
        assert!(parse_command("auto x").is_err());
    }

    #[test]
    fn parses_where_with_code() {
        assert_eq!(parse_command("where copper_rocks"), Ok(Command::Where { code: "copper_rocks".to_string() }));
    }

    #[test]
    fn rejects_where_without_code() {
        assert!(parse_command("where").is_err());
    }
}