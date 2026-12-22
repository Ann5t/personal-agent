//! A low training error is not evidence of accuracy on new positions.
use super::*;

#[test]
#[ignore = "requires the Linux offline executor"]
fn held_out_positions_can_disprove_a_successful_fit() -> Result<()> {
    anyhow::ensure!(
        std::env::var_os("PA_TEST_SANDBOX").is_some(),
        "set PA_TEST_SANDBOX=1"
    );
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "位移标定")?;
    let pid = s.project;
    let file = s.upload("标定点.csv", true)?;
    let training = "0,0.25\n2,1.25\n4,2.25\n";
    s.db.execute(
        "INSERT INTO uploads VALUES(?,'linear',?)",
        params![file, key(training)],
    )?;
    s.append(file, training.as_bytes())?;
    s.finish_upload(file, training.len() as i64)?;
    let mut plan = sample();
    plan["title"] = json!("线性位移标定");
    plan["question"] = json!("标定点的最大残差能否小于 0.02 毫米");
    plan["metric"] = json!("最大残差（毫米）");
    plan["inputs"] = json!([file]);
    let program = r#"rows=[list(map(float,s.split(','))) for s in open('/input/$file')]
mx=sum(x for x,y in rows)/len(rows)
my=sum(y for x,y in rows)/len(rows)
a=sum((x-mx)*(y-my) for x,y in rows)/sum((x-mx)**2 for x,y in rows)
b=my-a*mx
e=max(abs(a*x+b-y) for x,y in rows)
print(json.dumps(dict(score=e,note='仅检验了给定标定点',state=[a,b],artifact=json.dumps([a,b]))))"#
        .replace("$file", &file.to_string());
    plan["program"] = json!(program);
    let id = propose_one(&mut s, &plan)?;
    assert_eq!(act(&s, id, 1, "start")["page"]["state"], "queued");
    let page = wait(&s, &mut Runner::default(), &Pool::default(), id, false)?;
    assert_eq!(page["state"], "target", "{page}");
    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.project = pid;
    let raw = act(&s, id, 2, "raw");
    let trial = &raw["page"]["trial"];
    let evidence = &trial["evidence"];
    let inputs = evidence["snapshot"]["inputs"]
        .as_array()
        .context("input versions")?;
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["id"], file);
    assert_eq!(inputs[0]["digest"], key(training));
    let source = act(&s, id, 2, "program");
    let executed = source["page"]["trial"]["source"]
        .as_str()
        .context("program")?;
    assert_eq!(executed, plan::program(&plan, 1, &Value::Null, None)?);
    assert!(executed.ends_with(&format!("{program}\n")));
    assert_eq!(evidence["program_digest"], key(executed));
    assert_eq!(
        evidence["output_digest"],
        key(trial["raw"].as_str().context("output")?)
    );
    let artifact = act(&s, id, 2, "artifact");
    let [a, b]: [f64; 2] = serde_json::from_str(
        artifact["page"]["trial"]["content"]
            .as_str()
            .context("coefficients")?,
    )?;
    assert_eq!([a, b], [0.5, 0.25]);
    // Independent observations stay outside the fitting program. The last
    // one is deliberately out of tolerance, outside the calibrated interval.
    let residuals = [(1., 0.755), (3., 1.735), (5., 2.812)].map(|(x, y)| (a * x + b - y).abs());
    assert_eq!(residuals.map(|v| v < 0.02), [true, true, false]);
    assert!((residuals[2] - 0.062).abs() < 1e-10);
    Ok(())
}
