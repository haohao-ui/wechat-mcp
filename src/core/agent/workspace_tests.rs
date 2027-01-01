use super::*;
use std::{os::unix::fs::symlink, path::PathBuf};

struct Local {
    fixture: Fixture,
    role: String,
    root: PathBuf,
}
impl Drop for Local {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Local {
    fn new() -> Self {
        let fixture = Fixture::new();
        let role = fixture.stage(json!({"skills":[]})).role_id;
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(uuid::Uuid::new_v4().to_string());
        for d in ["products/data", "templates", "out"] {
            fs::create_dir_all(root.join(d)).unwrap()
        }
        let s = Self {
            fixture,
            role,
            root,
        };
        assert_eq!(s.cmd(json!({"op":"get"})).unwrap()["generation"], 0);
        s.save("out", 0).unwrap();
        s
    }
    fn save(&self, out: &str, g: u64) -> Result<Value> {
        self.cmd(json!({"op":"save","generation":g,"sources":[self.root.join("products")],"templates":[self.root.join("templates")],"output":self.root.join(out)}))
    }
    fn cmd(&self, mut req: Value) -> Result<Value> {
        req["account_id"] = json!("shop");
        req["role_id"] = json!(self.role);
        workspace::control(&self.fixture.store, &self.fixture.ctx, &req, &self.root)
    }
}
#[test]
fn workspace_read_only_and_never_overwrite() {
    let s = Local::new();
    let src = s.root.join("products/data/价目.csv");
    fs::write(&src, "商品,单价\nA,18").unwrap();
    assert_eq!(
        s.cmd(json!({"op":"preview","path":src,"generation":1}))
            .unwrap()["text"],
        "商品,单价\nA,18"
    );
    let pi = s.root.join("templates/PI.md");
    fs::write(&pi, "PI {{客户}}").unwrap();
    let fields = s
        .cmd(json!({"op":"inspect","path":pi,"generation":1}))
        .unwrap();
    let req = json!({"op":"fill","path":pi,"generation":1,"digest":fields["digest"],"values":{"客户":"小王"},"output":pi});
    let a = s.cmd(req.clone()).unwrap();
    let b = s.cmd(req.clone()).unwrap();
    assert_ne!(a, b);
    for f in [a, b] {
        let path = PathBuf::from(f["path"].as_str().unwrap());
        assert!(path.starts_with(s.root.join("out")));
        assert_eq!(fs::read_to_string(&path).unwrap(), "PI 小王");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(fs::read_to_string(&pi).unwrap(), "PI {{客户}}");
    fs::write(pi, "changed").unwrap();
    assert_eq!(s.cmd(req).unwrap_err().0, "workspace_changed");
}
#[test]
fn workspace_path_boundaries() {
    let s = Local::new();
    assert_eq!(
        s.save("products/data", 1).unwrap_err().0,
        "workspace_overlap"
    );
    assert!(s.save("templates", 1).is_err());
    assert!(s.save("", 1).is_err());
    assert!(s.save("out", 0).is_err());
    let private = s.root.join("out/secret.txt");
    fs::write(&private, "private").unwrap();
    symlink(&private, s.root.join("products/link.txt")).unwrap();
    symlink(s.root.join("out"), s.root.join("products/nested")).unwrap();
    fs::hard_link(&private, s.root.join("products/hard.txt")).unwrap();
    for rel in [
        "products/link.txt",
        "products/hard.txt",
        "products/nested/secret.txt",
        "products/../out/secret.txt",
        "out/secret.txt",
    ] {
        assert!(
            s.cmd(json!({"op":"preview","path":s.root.join(rel),"generation":1}))
                .is_err()
        );
    }
    fs::rename(s.root.join("out"), s.root.join("old")).unwrap();
    fs::create_dir(s.root.join("out")).unwrap();
    assert!(
        s.cmd(json!({"op":"order","generation":1,"table":"A,B\n1,2","format":"xlsx"}))
            .is_err()
    );
    assert_eq!(s.root.join("out").read_dir().unwrap().count(), 0);
}
#[test]
fn workspace_not_available_to_skill_dispatch_or_other_roles() {
    let s = Local::new();
    let req = json!({"op":"get","role_id":s.role,"account_id":"other"});
    assert!(workspace::control(&s.fixture.store, &s.fixture.ctx, &req, &s.root).is_err());
    assert!(s.fixture.cmd(req).is_err());
    let mut r = legacy_seed(&s.fixture.ctx, true, 0).unwrap();
    r.role_id = "role_other".to_string();
    r = r.seal().unwrap();
    s.fixture.write(Mutation::SaveRole(r.clone())).unwrap();
    let other = workspace::control(
        &s.fixture.store,
        &s.fixture.ctx,
        &json!({"op":"get","role_id":r.role_id,"account_id":"shop"}),
        &s.root,
    )
    .unwrap();
    assert_eq!(other["generation"], 0);
    assert_eq!(other["output"], Value::Null);
    let own = s.cmd(json!({"op":"get"})).unwrap();
    for group in ["sources", "templates", "output"] {
        assert_ne!(other["defaults"][group], own["defaults"][group]);
    }
}

#[test]
fn workspace_removing_missing_mounts_does_not_delete_files() {
    let s = Local::new();
    fs::write(s.root.join("out/keep.txt"), "keep").unwrap();
    for name in ["products", "templates"] {
        fs::rename(s.root.join(name), s.root.join(format!("{name}-moved"))).unwrap();
    }
    s.cmd(json!({"op":"save","generation":1,"sources":[],"templates":[s.root.join("templates")],"output":s.root.join("out")})).unwrap();
    s.cmd(json!({"op":"save","generation":2,"sources":[],"templates":[]}))
        .unwrap();
    assert_eq!(
        fs::read_to_string(s.root.join("out/keep.txt")).unwrap(),
        "keep"
    );
    assert!(
        s.cmd(json!({"op":"order","generation":1,"table":"A,B\n1,2","format":"csv"}))
            .is_err()
    );
    let output = s
        .cmd(json!({"op":"order","generation":3,"table":"A,B\n1,2","format":"csv"}))
        .unwrap();
    assert!(
        PathBuf::from(output["path"].as_str().unwrap()).starts_with(s.root.join("Downloads/Wbot"))
    );
}

#[test]
fn workspace_defaults_are_local_and_used_for_all_three_actions() {
    let s = Local::new();
    let cleared = s
        .cmd(json!({"op":"save","generation":1,"sources":[],"templates":[]}))
        .unwrap();
    let defaults = &cleared["defaults"];
    assert_eq!(defaults, &s.cmd(json!({"op":"get"})).unwrap()["defaults"]);
    assert!(!s.root.join("Downloads").exists());
    for group in ["sources", "templates", "output"] {
        let resolved = s
            .cmd(json!({"op":"folder","group":group,"generation":2}))
            .unwrap();
        assert_eq!(resolved["path"], defaults[group]);
        assert!(PathBuf::from(resolved["path"].as_str().unwrap()).is_dir());
    }
    let dir = |k: &str| PathBuf::from(defaults[k].as_str().unwrap());
    let product = dir("sources").join("价格.csv");
    fs::write(&product, "名称,价格\n咖啡,23").unwrap();
    let preview = s
        .cmd(json!({"op":"preview","generation":2,"path":product}))
        .unwrap();
    assert!(preview["text"].as_str().unwrap().contains("咖啡"));
    let pi = dir("templates").join("PI.md");
    fs::write(&pi, "PI {{客户}}").unwrap();
    let data = s
        .cmd(json!({"op":"inspect","generation":2,"path":pi}))
        .unwrap();
    let filled=s.cmd(json!({"op":"fill","generation":2,"path":pi,"digest":data["digest"],"values":{"客户":"测试"}})).unwrap();
    assert_eq!(
        PathBuf::from(filled["path"].as_str().unwrap()).parent(),
        Some(dir("output").as_path())
    );
    assert_eq!(fs::read_to_string(&pi).unwrap(), "PI {{客户}}");
    let updated = s
        .cmd(json!({"op":"save","generation":2,"sources":[s.root.join("products")],"templates":[]}))
        .unwrap();
    assert_eq!(updated["defaults"], *defaults);
    assert!(
        s.cmd(json!({"op":"preview","generation":3,"path":product}))
            .is_err()
    );
    assert!(product.is_file());
    assert!(
        s.cmd(
            json!({"op":"save","generation":3,"sources":[],"templates":[],"output":dir("sources")})
        )
        .is_err()
    );
}

#[test]
fn workspace_default_cannot_follow_links_or_write_under_a_readonly_mount() {
    let s = Local::new();
    fs::create_dir(s.root.join("Downloads")).unwrap();
    assert!(
        s.cmd(
            json!({"op":"save","generation":1,"sources":[s.root.join("Downloads")],"templates":[]})
        )
        .is_err()
    );
    assert!(!s.root.join("Downloads/Wbot").exists());
    s.cmd(json!({"op":"save","generation":1,"sources":[],"templates":[]}))
        .unwrap();
    symlink(s.root.join("products"), s.root.join("Downloads/Wbot")).unwrap();
    assert!(
        s.cmd(json!({"op":"order","generation":2,"table":"A,B\n1,2","format":"xlsx"}))
            .is_err()
    );
    assert_eq!(s.root.join("products").read_dir().unwrap().count(), 1);
}

#[test]
fn workspace_operator_upload_browse_and_never_replace() {
    let s = Local::new();
    let src = s.root.join("报价.txt");
    fs::write(&src, "first").unwrap();
    let upload = json!({"op":"upload","generation":1,"relative":"data","path":src});
    let dest = s.root.join("products/data/报价.txt");
    assert_eq!(s.cmd(upload.clone()).unwrap()["path"], json!(dest));
    assert_eq!(fs::read_to_string(&src).unwrap(), "first");
    fs::write(&src, "changed").unwrap();
    assert_eq!(s.cmd(upload).unwrap_err().0, "workspace_exists");
    assert_eq!(
        s.cmd(json!({"op":"preview","generation":1,"path":dest}))
            .unwrap()["text"],
        "first"
    );
    let dir = s.root.join("products/data");
    symlink(&src, dir.join("alias.txt")).unwrap();
    for n in [".hidden.txt", "~$tmp.xlsx", "ignored.command"] {
        fs::write(dir.join(n), "ignored").unwrap();
    }
    let listed = s
        .cmd(json!({"op":"browse","generation":1,"relative":"data"}))
        .unwrap();
    assert_eq!(
        listed["entries"],
        json!([{"name":"报价.txt","size":5,"folder":false,"grant":{"private":false,"contacts":[]},"explicit":false}])
    );
    assert_eq!(
        s.cmd(json!({"op":"browse","generation":1,"relative":""}))
            .unwrap()["entries"][0]["folder"],
        true
    );
}

#[test]
fn workspace_library_rejects_escape_stale_and_unsupported() {
    let s = Local::new();
    let src = s.root.join("upload.txt");
    fs::write(&src, "test").unwrap();
    symlink(s.root.join("out"), s.root.join("products/alias")).unwrap();
    for relative in ["../out", "alias", "/tmp", ".hidden"] {
        for op in ["upload", "browse"] {
            assert!(
                s.cmd(json!({"op":op,"path":src,"generation":1,"relative":relative}))
                    .is_err()
            );
        }
    }
    for path in ["bad.command", "bad.xlsx", "link.txt"] {
        let file = s.root.join(path);
        if path == "link.txt" {
            symlink(&src, &file).unwrap();
        } else {
            fs::write(&file, "invalid").unwrap();
        }
        assert!(
            s.cmd(json!({"op":"upload","generation":1,"relative":"","path":file}))
                .is_err()
        );
    }
    assert_eq!(
        s.cmd(json!({"op":"upload","generation":0,"relative":"","path":src}))
            .unwrap_err()
            .0,
        "workspace_changed"
    );
    assert!(!s.root.join("out/upload.txt").exists());
    assert!(!s.root.join("products/upload.txt").exists());
}

impl Local {
    fn share(&self, name: &str, g: u64) {
        self.cmd(json!({"op":"library","enabled":true,"name":name,"index":0,"grant":{"contacts":["buyer"]},"generation":g})).unwrap();
    }
    fn library_turn(&self, text: &str, cid: &str, group: bool) -> Turn {
        self.with_history(text, cid, group, None)
    }
    fn with_history(
        &self,
        text: &str,
        cid: &str,
        group: bool,
        history: Option<(&rusqlite::Connection, &str)>,
    ) -> Turn {
        let f = &self.fixture;
        let entry = f
            .store
            .list(&f.ctx)
            .unwrap()
            .1
            .into_iter()
            .find(|r| r.role_id == self.role)
            .unwrap();
        let r = f
            .store
            .role(
                &f.ctx,
                &RoleRef {
                    role_id: self.role.clone(),
                    revision_id: entry.draft_revision_id,
                },
            )
            .unwrap();
        let mut turn = f.turn(&r, text);
        workspace::library::attach(
            &f.store,
            &r,
            "shop",
            cid,
            group,
            text,
            history,
            turn.snapshot.as_mut().unwrap(),
        )
        .unwrap();
        turn
    }
    fn hit(&self, text: &str) -> Value {
        self.library_turn(text, "buyer", false).snapshot.unwrap()["library"].clone()
    }
    fn index(&self, g: u64) -> Value {
        self.cmd(json!({"op":"sync","generation":g})).unwrap()
    }
}

#[tokio::test]
async fn library_product_fts_scope_revoke_and_retry() {
    let s = Local::new();
    let f = &s.fixture;
    f.write(Mutation::Activate).unwrap();
    let price = s.root.join("products/data/spec.md");
    fs::write(
        &price,
        "A100 星云杯，内胆为钛合金，容量 420ml。\n\n售后政策：保修一年",
    )
    .unwrap();
    let q = "A100是什么材质？";
    assert!(s.hit(q).is_null());
    s.share("data", 1);
    assert_eq!(s.index(2)["changed"], 1);
    assert_eq!(s.index(2)["changed"], 0);
    let mut turn = s.library_turn(q, "buyer", false);
    let (direct, trace) = execute(&f.store.root, &f.cfg, "buyer", &mut turn).await;
    assert!(direct.is_none());
    let trace = trace.unwrap();
    assert_eq!(trace["sources"][0]["file"], "0/data/spec.md");
    let compiled = turn.snapshot.as_ref().unwrap()["compiled"]
        .as_str()
        .unwrap();
    assert!(compiled.contains("钛合金") && !compiled.contains("spec.md"));
    assert!(s.hit("售后政策是什么？")["trace"]["sources"].is_array());
    assert!(
        s.library_turn(q, "other", false)
            .snapshot
            .unwrap()
            .get("library")
            .is_none()
    );
    assert!(
        s.library_turn(q, "group", true)
            .snapshot
            .unwrap()
            .get("library")
            .is_none()
    );
    assert!(still_allowed(
        &f.store.root,
        &f.cfg,
        "shop",
        "buyer",
        "alice",
        &trace
    ));
    fs::write(&price, "A100 不锈钢，容量 250ml").unwrap();
    assert!(!still_allowed(
        &f.store.root,
        &f.cfg,
        "shop",
        "buyer",
        "alice",
        &trace
    ));
    assert_eq!(s.index(2)["changed"], 1);
    assert!(
        s.library_turn(q, "buyer", false).snapshot.unwrap()["compiled"]
            .as_str()
            .unwrap()
            .contains("不锈钢")
    );
    let t = s.hit(q);
    s.cmd(json!({"op":"library","generation":2,"index":0,"name":"data/spec.md","grant":{}}))
        .unwrap();
    assert!(!still_allowed(
        &f.store.root,
        &f.cfg,
        "shop",
        "buyer",
        "alice",
        &t["trace"]
    ));
    s.index(3);
    assert!(
        !s.hit(q)["trace"]["sources"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
    );
    fs::remove_file(&price).unwrap();
    assert_eq!(s.index(3)["count"], 0);
}

#[tokio::test]
async fn library_excel_quote_exact_tiers_expiry_conflict_and_revocation() {
    let s = Local::new();
    let f = &s.fixture;
    f.write(Mutation::Activate).unwrap();
    let table = "型号,产品,100个,500个,1000个,有效期至\nA100,星云杯,12.00,10.50,9.80,2099-12-31\nA200,保温杯,20.00,19,18,2001-01-01";
    let order = s
        .cmd(json!({"op":"order","generation":1,"format":"xlsx","table":table}))
        .unwrap();
    fs::copy(
        order["path"].as_str().unwrap(),
        s.root.join("products/data/价格.xlsx"),
    )
    .unwrap();
    s.share("data", 1);
    assert_eq!(s.index(2)["failed"], 0);
    let q = "A100 采购500个，多少钱？";
    let mut turn = s.library_turn(q, "buyer", false);
    let (direct, trace) = execute(&f.store.root, &f.cfg, "buyer", &mut turn).await;
    let reply = direct.unwrap().reply;
    assert!(
        reply.contains("10.50元") && reply.contains("5250.00元"),
        "{reply}"
    );
    let trace = trace.unwrap();
    assert!(
        trace["sources"][0]["location"]
            .as_str()
            .unwrap()
            .ends_with("!D2")
    );
    for (qty, price) in [
        (100, "12.00元"),
        (499, "12.00元"),
        (999, "10.50元"),
        (1000, "9.80元"),
    ] {
        assert!(
            s.hit(&format!("a100 {qty}个价格"))["reply"]
                .as_str()
                .unwrap()
                .contains(price)
        );
    }
    for text in [
        "A100 99个多少钱",
        "A200 500个价格",
        "A100 1.5个报价",
        "A100 100个或500个多少钱",
        "A100 含税报价",
        "A100 A200 500个多少钱",
    ] {
        assert!(
            !s.hit(text)["reply"].as_str().unwrap().contains("合计"),
            "{text}"
        );
    }
    fs::write(s.root.join("products/data/价格.csv"), table).unwrap();
    s.index(2);
    assert!(!s.hit(q)["reply"].as_str().unwrap().contains("合计"));
    assert!(!still_allowed(
        &f.store.root,
        &f.cfg,
        "shop",
        "buyer",
        "alice",
        &trace
    ));
    s.cmd(json!({"op":"library","generation":2,"enabled":false}))
        .unwrap();
    assert!(!still_allowed(
        &f.store.root,
        &f.cfg,
        "shop",
        "buyer",
        "alice",
        &trace
    ));
    assert!(s.hit(q).is_null());
    assert_eq!(s.index(3)["count"], 0);
}

#[test]
fn library_retarget_rejects_previous_grants_and_symlink() {
    let s = Local::new();
    let p = s.root.join("products/data/a.md");
    fs::write(&p, "A100 内部资料").unwrap();
    symlink(&p, s.root.join("products/alias.md")).unwrap();
    assert!(s.cmd(json!({"op":"library","generation":1,"enabled":true,"index":0,"name":"alias.md","grant":{"private":true}})).is_err());
    s.share("data/a.md", 1);
    s.index(2);
    let changed = s
        .cmd(json!({"op":"save","generation":2,"sources":[],"templates":[]}))
        .unwrap();
    assert_eq!(changed["retrieval"], false);
    assert!(s.hit("A100").is_null());
}

#[test]
fn library_exact_code_prioritizes_attributes_and_deduplicates() {
    let s = Local::new();
    let spec = "MX_731 容量错误\n\nMX 731 容量错误\n\nMX-731 包装\n\nMX-731 售后\n\nMX-731 参数\n\nMX-731 参数\n\nMX-731 内胆容量为 465 毫升";
    fs::write(s.root.join("products/data/a.md"), spec).unwrap();
    s.share("data", 1);
    s.index(2);
    let turn = s.library_turn("MX-731 内胆容量多少？", "buyer", false);
    let snap = turn.snapshot.unwrap();
    let compiled: Value = serde_json::from_str(snap["compiled"].as_str().unwrap()).unwrap();
    let evidence = &compiled["library_evidence"];
    assert_eq!(evidence[0], "MX-731 内胆容量为 465 毫升");
    assert!(!evidence.to_string().contains("错误"));
    assert_eq!(snap["library"]["trace"]["sources"][0]["location"], "段落 7");
    assert_eq!(snap["library"]["trace"]["product_code"], "MX-731");
    assert_eq!(evidence.as_array().unwrap().len(), 3);
}

#[test]
fn library_followup_requires_adjacent_verified_private_turn_and_rechecks_price() {
    let s = Local::new();
    let doc = s.root.join("products/data/a.md");
    let price = s.root.join("products/data/price.csv");
    fs::write(&doc, "MX731 内胆材质为纯钛").unwrap();
    fs::write(&price, "型号,单价\nMX731,11.36\nMX732,19.99").unwrap();
    s.share("data", 1);
    s.index(2);
    let first = s
        .library_turn("MX731 材质？", "buyer", false)
        .snapshot
        .unwrap();
    let db = adjacent_turn_db(&first);
    let ask = |text: &str| {
        s.with_history(text, "buyer", false, Some((&db, "question")))
            .snapshot
            .unwrap()["library"]
            .clone()
    };
    let q = "那 600 个多少钱？";
    assert_eq!(ask(q)["trace"]["follow_up"], true);
    assert_eq!(ask(q)["trace"]["total_cents"], 681600);
    assert_eq!(ask("600pcs多少钱")["trace"]["total_cents"], 681600);
    assert_eq!(
        ask("这款采购600个，单价和总价是多少？")["trace"]["sku"],
        "MX731"
    );
    assert_eq!(ask("MX732 600个多少钱")["trace"]["unit_cents"], 1999);
    assert!(s.hit(q)["trace"]["sku"].is_null());
    for bad in [
        "另一款600个多少钱",
        "600个含税价格",
        "那600个或800个多少钱",
        "A999 600个报价",
        "要600个",
    ] {
        assert!(ask(bad)["trace"]["sku"].is_null(), "{bad}");
    }
    fs::write(&price, "型号,单价\nMX731,9.99").unwrap();
    assert!(ask(q)["trace"]["sku"].is_null());
    s.index(2);
    assert_eq!(ask(q)["trace"]["total_cents"], 599400);
    for test in [
        "UPDATE sends SET echo_observed=0",
        "UPDATE messages SET sender='self_other' WHERE seq=2",
        "UPDATE messages SET observed_at=0",
        "UPDATE messages SET seq=9 WHERE seq=3",
        "UPDATE messages SET account_id='other'",
        "UPDATE messages SET contact_id='other' WHERE seq=2",
        "UPDATE brain_turns SET snapshot_json=json_set(snapshot_json,'$.library.trace.revision','other')",
        "UPDATE brain_turns SET snapshot_json=json_set(snapshot_json,'$.library.trace.role_id','other')",
        "UPDATE brain_turns SET snapshot_json=json_set(snapshot_json,'$.library.trace.generation',1)",
        "UPDATE brain_turns SET snapshot_json=json_set(snapshot_json,'$.library.trace.group',json('true'))",
    ] {
        db.execute_batch("SAVEPOINT changed").unwrap();
        db.execute_batch(test).unwrap();
        assert!(ask(q)["trace"]["sku"].is_null(), "{test}");
        db.execute_batch("ROLLBACK TO changed; RELEASE changed")
            .unwrap();
    }
    fs::write(doc, "MX731 新版").unwrap();
    assert!(ask(q)["trace"]["sku"].is_null());
}

fn adjacent_turn_db(first: &Value) -> rusqlite::Connection {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE messages(account_id,contact_id,seq,message_id,send_key,sender,capture,kind,observed_at);
        CREATE TABLE sends(send_key,contact_id,echo_observed,status);
        CREATE TABLE brain_turns(account_id,contact_id,send_key,turn_id,snapshot_json);
        INSERT INTO sends VALUES('sent','buyer',1,'triggered');").unwrap();
    let now = crate::core::history::store::now_ms();
    db.execute("INSERT INTO messages VALUES('shop','buyer',2,'out','sent','bot','live','text',?1),('shop','buyer',3,'question',NULL,'customer','live','text',?1)",[now]).unwrap();
    db.execute(
        "INSERT INTO brain_turns VALUES('shop','buyer','sent','sent',?)",
        [first.to_string()],
    )
    .unwrap();
    db
}

#[test]
fn library_private_followup_explains_two_verified_excel_tiers() {
    let s = Local::new();
    let table = "型号,产品,100个,500个,1000个,有效期至\nLX842,随行杯,13.8,12.47,10.21,2099-12-31";
    let order = s
        .cmd(json!({"op":"order","generation":1,"format":"xlsx","table":table}))
        .unwrap();
    let path = s.root.join("products/data/price.xlsx");
    fs::copy(order["path"].as_str().unwrap(), &path).unwrap();
    s.share("data", 1);
    s.index(2);
    let first = s
        .library_turn("LX842 600个多少钱", "buyer", false)
        .snapshot
        .unwrap();
    let db = adjacent_turn_db(&first);
    let ask = |q: &str| {
        s.with_history(q, "buyer", false, Some((&db, "question")))
            .snapshot
            .unwrap()
    };
    let set = |snap: &Value| {
        db.execute("UPDATE brain_turns SET snapshot_json=?", [snap.to_string()])
            .unwrap();
    };
    let next = ask("那100 个多少钱？");
    assert_eq!(next["library"]["trace"]["previous_quantity"], 600);
    set(&next);
    for q in [
        "为什么100 单价高了，这个增加是什么费用",
        "为什么100个比600个贵？",
        "怎么单价不一样",
        "为什么涨价了？",
    ] {
        let detail = ask(q);
        let r = &detail["library"];
        let answer = r["reply"].as_str().unwrap();
        assert!(
            answer.contains("13.80元")
                && answer.contains("12.47元")
                && answer.contains("1.33元")
                && answer.contains("阶梯"),
            "{q} {answer}"
        );
        assert!(
            r["trace"]["sources"][0]["location"]
                .as_str()
                .unwrap()
                .ends_with("!C2")
        );
        assert!(
            r["trace"]["sources"][1]["location"]
                .as_str()
                .unwrap()
                .ends_with("!D2")
        );
        assert!(workspace::library::verify(&s.fixture.store, "shop", "buyer", &r["trace"]).is_ok());
    }
    let explanation = ask("为什么100单价高了");
    set(&explanation);
    assert_eq!(ask("数量 100")["library"]["trace"]["total_cents"], 138000);
    assert_eq!(
        ask("那1000个呢？")["library"]["trace"]["total_cents"],
        1021000
    );
    for q in [
        "为什么200比600贵",
        "别的产品为什么贵",
        "另一款数量100",
        "那100个含税呢",
        "为什么100.5个贵",
        "数量-100",
        "数量1.5",
    ] {
        assert!(ask(q)["library"]["trace"]["unit_cents"].is_null(), "{q}");
    }
    assert!(
        s.with_history("为什么贵了", "buyer", true, Some((&db, "question")))
            .snapshot
            .unwrap()["library"]["trace"]["sku"]
            .is_null()
    );
    db.execute("UPDATE sends SET echo_observed=0", []).unwrap();
    assert!(ask("数量100")["library"]["trace"]["sku"].is_null());
    db.execute("UPDATE sends SET echo_observed=1", []).unwrap();
    fs::write(&path, "changed").unwrap();
    assert!(ask("为什么贵了")["library"]["trace"]["sku"].is_null());
    assert!(
        workspace::library::verify(
            &s.fixture.store,
            "shop",
            "buyer",
            &explanation["library"]["trace"]
        )
        .is_err()
    );
}
