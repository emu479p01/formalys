use formalys::server::load_app;
use rusqlite::Connection;

#[test]
fn server_start_adds_ai_tables_to_the_1_0_baseline() {
    let path = std::env::temp_dir().join(format!("formalys-ai-{}", getrandom::u64().unwrap()));
    std::fs::create_dir(&path).unwrap();
    let db = Connection::open(path.join("web.db")).unwrap();
    for script in [
        include_str!("../src/schema/00_instance.sql"),
        include_str!("../src/schema/10_auth.sql"),
        include_str!("../src/schema/20_meta.sql"),
        include_str!("../src/schema/30_data.sql"),
        include_str!("../src/schema/40_access.sql"),
        include_str!("../src/schema/50_exchange.sql"),
        include_str!("../src/schema/60_output.sql"),
        include_str!("../src/schema/70_exchange_meta.sql"),
        include_str!("../src/schema/80_integrations.sql"),
        include_str!("../src/schema/90_system.sql"),
    ] {
        db.execute_batch(script).unwrap();
    }
    db.execute_batch(
        "PRAGMA user_version=11;
         INSERT INTO web_identity VALUES(1,'test','DEV','https://forms.example.test');
         INSERT INTO FW_AuthConfig(id,owner_email) VALUES(1,'owner@example.test');
         INSERT INTO FW_Account(id,email,display_name) VALUES(1,'owner@example.test','Owner');
         INSERT INTO FW_InstanceOwner VALUES(1,1);",
    )
    .unwrap();
    std::fs::write(
        path.join("instance.json"),
        r#"{"schema":11,"instance":"test","env":"DEV","origin":"https://forms.example.test"}"#,
    )
    .unwrap();
    let tables = || {
        db.query_row(
            "SELECT count(*) FROM pragma_table_list WHERE name IN ('FW_AiToken','FW_AiProposal') AND strict=1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(tables(), 0);
    drop(load_app(&path).unwrap());
    drop(load_app(&path).unwrap());
    assert_eq!(tables(), 2);
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        11
    );
    assert_eq!(
        db.query_row("SELECT account_id FROM FW_InstanceOwner", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}
