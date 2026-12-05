use domjudge_problems::logic::{IcpcZip, Manifest, Parser, blob_key};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, bytes) in files {
        archive
            .start_file(*path, SimpleFileOptions::default())
            .unwrap();
        archive.write_all(bytes).unwrap();
    }
    archive.finish().unwrap().into_inner()
}

#[test]
fn imports_multipass_package_with_grouped_identical_contents() {
    let entries: &[(&str, &[u8])] = &[
        ("example/problem.yaml", b"problem_format_version: 2025-09\nname:\n  en: Example\ntype: scoring multi-pass\nvalidation: custom multi-pass\nlimits:\n  validation_passes: 4\n  time_limit: 2\n  compilation_time: 41\n  compilation_memory: 768\n  validation_time: 7\n  validation_memory: 123\n  validation_output: 3\n"),
        ("example/problem_statement/problem.en.md", b"# Example"),
        ("example/attachments/kit.txt", b"attachment"),
        ("example/included_files/main.h", b"include"),
        ("example/include/default/include.h", b"modern include"),
        ("example/include/cpp/include.h", b"language include"),
        ("example/output_validators/checker/run", b"checker"),
        ("example/submissions/accepted/reference.py", b"return"),
        ("example/data/sample/s1.in", b"1\n"),
        ("example/data/sample/s1.ans", b"2\n"),
        ("example/data/secret/g1/test_group.yaml", b"max_score: 10\noutput_validator_args: [float_absolute_tolerance, '1e-6']\n"),
        ("example/data/secret/g1/testdata.yaml", b"score: 2\n"),
        ("example/data/sample/testdata.yaml", b"accept_score: 1\n"),
        ("example/data/secret/g1/a.in", b"1\n"),
        ("example/data/secret/g1/a.ans", b"2\n"),
        ("example/data/secret/g1/a.yaml", b"args: ['two words', '--entry']\noutput_validator_args: []\n"),
        ("example/data/secret/g1/a.files/nested/input.in", b"private input\n"),
        ("example/data/secret/g1/b.in", b"1\n"),
        ("example/data/secret/g1/b.ans", b"2\n"),
    ];
    let first = IcpcZip.parse(&zip(entries)).unwrap();
    let mut reverse = entries.to_vec();
    reverse.reverse();
    let second = IcpcZip.parse(&zip(&reverse)).unwrap();
    assert_eq!(first.manifest_hash, second.manifest_hash);
    let m: Manifest =
        serde_json::from_slice(&first.blobs[&blob_key(&first.manifest_hash)]).unwrap();
    assert_eq!(m.name, "Example");
    assert_eq!(m.validation_mode, "multi-pass");
    assert_eq!(m.limits["validation_passes"], 4);
    for (key, expected) in [
        ("compilation_time", 41),
        ("compilation_memory", 768),
        ("validation_time", 7),
        ("validation_memory", 123),
        ("validation_output", 3),
    ] {
        assert_eq!(m.limits[key], expected);
    }
    assert!(m.scoring && m.testcases[0].sample);
    assert_eq!(m.testcases[1].group, "data/secret/g1");
    let options = &m.testcase_options["data/secret/g1/a"];
    let config = options.config.as_ref().unwrap();
    assert_eq!(config.args.as_deref().unwrap(), &["two words", "--entry"]);
    assert_eq!(config.output_validator_args.as_deref(), Some([].as_slice()));
    assert_eq!(
        options.files[0].path,
        "data/secret/g1/a.files/nested/input.in"
    );
    assert_eq!(m.groups["data/secret/g1"]["max_score"], 10);
    assert_eq!(
        m.groups["data/secret/g1"]["output_validator_args"][1],
        "1e-6"
    );
    assert_eq!(m.groups["data/sample"]["accept_score"], 1);
    assert_ne!(m.testcases[1].id, m.testcases[2].id);
    assert_eq!(m.testcases[1].input.key, m.testcases[2].input.key);
    assert_eq!(m.output_validators.len(), 1);
    assert_eq!(m.submissions["accepted"].len(), 1);
    assert_eq!(m.includes.len(), 3);
    assert!(
        m.includes
            .iter()
            .any(|b| b.path == "include/default/include.h")
    );
    assert!(m.includes.iter().any(|b| b.path == "include/cpp/include.h"));
    assert_eq!(m.attachments.len(), 1);
}

#[test]
fn imports_domjudge_ini_time_limit_and_legacy_validator() {
    let package = IcpcZip
        .parse(&zip(&[
            (
                "domjudge-problem.ini",
                b"name='Legacy'\ntimelimit=1.5\nspecial_compare=example_cmp\n",
            ),
            ("data/secret/t.in", b"1"),
            ("data/secret/t.ans", b"1"),
        ]))
        .unwrap();
    assert_eq!(package.manifest.name, "Legacy");
    assert_eq!(package.manifest.limits["time_limit"], 1.5);
    assert_eq!(package.manifest.validation_mode, "custom");
}

#[test]
fn testcase_only_import_extends_snapshot_without_reuploading_its_blobs() {
    let base = IcpcZip
        .parse(&zip(&[
            ("problem.yaml", b"name: Original\n"),
            ("problem.txt", b"statement"),
            ("data/secret/a.in", b"1"),
            ("data/secret/a.ans", b"2"),
        ]))
        .unwrap();
    let patch = IcpcZip
        .parse(&zip(&[
            ("patch/data/secret/b.in", b"3"),
            ("patch/data/secret/b.ans", b"4"),
        ]))
        .unwrap();
    assert!(patch.is_testcase_patch());
    let statement_key = base.manifest.statements[0].key.clone();
    let merged = patch.merge_testcases(base.manifest).unwrap();
    assert_eq!(merged.manifest.name, "Original");
    assert_eq!(merged.manifest.testcases.len(), 2);
    assert_eq!(merged.manifest.statements[0].key, statement_key);
    assert!(!merged.blobs.contains_key(&statement_key));
}

#[test]
fn recognizes_bapctools_statement_source_without_mistaking_assets_for_statements() {
    let package = IcpcZip
        .parse(&zip(&[
            (
                "sum/problem.yaml",
                b"problem_format_version: '2025-09'\nname:\n  en: Sum\n",
            ),
            (
                "sum/statement/problem.en.tex",
                b"\\problemname{Sum}\nAdd two integers.",
            ),
            ("sum/statement/problem.zh.md", "求两数之和".as_bytes()),
            ("sum/statement/macros.tex", b"helper macros"),
            ("sum/statement/assets/problem.en.tex", b"nested fixture"),
            ("sum/data/secret/s.in", b"1 2\n"),
            ("sum/data/secret/s.ans", b"3\n"),
        ]))
        .unwrap();
    let paths = package
        .manifest
        .statements
        .iter()
        .map(|blob| blob.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        vec!["statement/problem.en.tex", "statement/problem.zh.md"]
    );
    let source = &package.manifest.statements[0];
    assert_eq!(
        package.blobs[&source.key].as_ref(),
        b"\\problemname{Sum}\nAdd two integers."
    );
    assert!(
        package
            .manifest
            .files
            .iter()
            .any(|file| file.path == "statement/macros.tex")
    );
}

#[test]
fn imports_legacy_bapctools_timelimit_with_modern_and_ini_precedence() {
    let baseline: &[(&str, &[u8])] = &[
        (".timelimit", b"2.75\n"),
        ("data/secret/01.in", b"1 2\n"),
        ("data/secret/01.ans", b"3\n"),
    ];
    for (yaml, ini, expected) in [
        (b"name: Sum\n".as_slice(), None, 2.75),
        (
            b"name: Sum\n".as_slice(),
            Some(b"timelimit=3.5\n".as_slice()),
            3.5,
        ),
        (
            b"name: Sum\nlimits:\n  time_limit: 4.5\n".as_slice(),
            Some(b"timelimit=3.5\n".as_slice()),
            4.5,
        ),
    ] {
        let mut entries = baseline.to_vec();
        entries.push(("problem.yaml", yaml));
        if let Some(ini) = ini {
            entries.push(("domjudge-problem.ini", ini));
        }
        let p = IcpcZip.parse(&zip(&entries)).unwrap();
        assert_eq!(p.manifest.limits["time_limit"], expected);
    }
}

#[test]
fn binds_catalog_limit_to_manifest_only_if_package_has_no_explicit_limit() {
    let entries: &[(&str, &[u8])] = &[
        ("problem.yaml", b"name: Sum\n"),
        ("data/secret/01.in", b"1 2\n"),
        ("data/secret/01.ans", b"3\n"),
    ];
    let package = IcpcZip.parse(&zip(entries)).unwrap();
    let original_hash = package.manifest_hash.clone();
    let enriched = package.with_catalog_time_limit(2.75).unwrap();
    assert_ne!(original_hash, enriched.manifest_hash);
    assert!(!enriched.blobs.contains_key(&blob_key(&original_hash)));
    let raw = &enriched.blobs[&blob_key(&enriched.manifest_hash)];
    let manifest: Manifest = serde_json::from_slice(raw).unwrap();
    assert_eq!(manifest.limits["time_limit"], 2.75);

    let explicit = IcpcZip
        .parse(&zip(&[entries, &[(".timelimit", b"1.75")]].concat()))
        .unwrap();
    let unchanged_hash = explicit.manifest_hash.clone();
    let unchanged = explicit.with_catalog_time_limit(2.75).unwrap();
    assert_eq!(unchanged.manifest_hash, unchanged_hash);
    assert_eq!(unchanged.manifest.limits["time_limit"], 1.75);
}

#[test]
fn legacy_expected_score_tag_is_a_verdict_alias() {
    let upstream =
        std::env::var_os("DJ_DOMJUDGE_BOOLFIND_REFERENCE").map(|path| std::fs::read(path).unwrap());
    let boolfind = upstream
        .as_deref()
        .unwrap_or(b"@EXPECTED_SCORE@: CORRECT\n");
    let package = IcpcZip
        .parse(&zip(&[
            ("problem.yaml", b"name: Verdict annotations"),
            ("data/secret/a.in", b"1"),
            ("data/secret/a.ans", b"2"),
            ("submissions/accepted/unannotated.cpp", b"int main(){}"),
            (
                "submissions/mixed-verdicts/boolfind-test-correct-different-tag.py",
                boolfind,
            ),
            (
                "submissions/mixed-verdicts/modern.py",
                b"# @EXPECTED_RESULTS@: CORRECT, WRONG-ANSWER\n",
            ),
            (
                "submissions/mixed-verdicts/ambiguous.cpp",
                b"// @EXPECTED_RESULTS@: CORRECT\n// @EXPECTED_SCORE@: WRONG-ANSWER\n",
            ),
            (
                "submissions/mixed-verdicts/numeric.cpp",
                b"// @expected_score@: 0.75\n",
            ),
        ]))
        .unwrap();
    let refs = package
        .manifest
        .reference_submissions
        .iter()
        .map(|r| {
            (
                r.path.rsplit('/').next().unwrap(),
                r.expected_verdicts.as_slice(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        refs.get("boolfind-test-correct-different-tag.py"),
        Some(&["CORRECT".to_owned()].as_slice())
    );
    assert_eq!(
        refs.get("modern.py"),
        Some(&["CORRECT".to_owned(), "WRONG-ANSWER".to_owned()].as_slice())
    );
    assert_eq!(
        refs.get("numeric.cpp"),
        Some(&["0.75".to_owned()].as_slice())
    );
    assert_eq!(
        refs.get("unannotated.cpp"),
        Some(&["CORRECT".to_owned()].as_slice())
    );
    assert!(!refs.contains_key("ambiguous.cpp"));
    assert!(
        package
            .manifest
            .files
            .iter()
            .any(|f| f.path.ends_with("ambiguous.cpp"))
    );
}

#[test]
fn modern_reference_score_rules_are_exact_ranges() {
    let files: &[(&str, &[u8])] = &[
        (
            "problem.yaml",
            b"problem_format_version: 2025-09\nname: Scores\ntype: [scoring]\n",
        ),
        ("data/secret/a.in", b"1"),
        ("data/secret/a.ans", b"2"),
        ("submissions/accepted/model.py", b"print(2)"),
        ("submissions/bench/alpha.py", b"print(2)"),
        ("submissions/bench/beta.py", b"print(2)"),
        ("submissions/bench/group/main.py", b"print(2)"),
        ("submissions/unconstrained/plain.py", b"print(2)"),
        (
            "submissions/submissions.yaml",
            br#"
accepted:
  score: 100
bench:
  score: [0, 8]
'bench/{alpha,beta}.py':
  score: [1, 4]
'bench/alpha*':
  score: 1.25
bench/group:
  secret:
    score: 0
"#,
        ),
    ];
    let package = IcpcZip.parse(&zip(files)).unwrap();
    let rows: Vec<_> = package
        .manifest
        .reference_submissions
        .iter()
        .map(|r| {
            let expected = r.expected_score.unwrap();
            (
                r.path.as_str(),
                expected.min,
                expected.max,
                r.expected_verdicts.is_empty(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("submissions/accepted/model.py", 100.0, 100.0, true),
            ("submissions/bench/alpha.py", 1.25, 1.25, true),
            ("submissions/bench/beta.py", 1.0, 4.0, true),
            ("submissions/bench/group", 0.0, 8.0, true),
        ]
    );
    assert!(package.manifest.scoring);

    let mut invalid = files.to_vec();
    invalid.last_mut().unwrap().1 = b"'bench/**':\n  score: 0\n";
    assert!(
        IcpcZip
            .parse(&zip(&invalid))
            .err()
            .unwrap()
            .to_string()
            .contains("invalid submissions.yaml selector")
    );
}

#[test]
fn modern_explicit_reference_verdicts_resolve_immutable_testcase_scopes() {
    let base = IcpcZip
        .parse(&zip(&[
            (
                "problem.yaml",
                b"problem_format_version: 2025-09\nname: Cases\n",
            ),
            ("data/sample/t.in", b"1"),
            ("data/sample/t.ans", b"2"),
            ("data/secret/phase/a.in", b"1"),
            ("data/secret/phase/a.ans", b"2"),
            ("submissions/bench/solution.py", b"print(2)"),
            ("submissions/other/unconstrained.py", b"print(2)"),
            (
                "submissions/submissions.yaml",
                br#"
bench:
  permitted: [AC, RTE]
'bench/solution*':
  secret/phase:
    required: [RTE]
    score: [0, 1]
  secret/phase/a:
    permitted: [RTE]
    judge_message: desired diagnostic
"#,
            ),
        ]))
        .unwrap();
    let rows = &base.manifest.reference_submissions;
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.path, "submissions/bench/solution.py");
    assert!(row.expected_verdicts.is_empty());
    assert!(row.expected_score.is_none());
    assert_eq!(row.testcase_expectations.len(), 3);
    assert_eq!(
        row.testcase_expectations[0].testcase_ids,
        ["data/sample/t", "data/secret/phase/a"]
    );
    assert_eq!(
        row.testcase_expectations[1].scope.as_deref(),
        Some("secret/phase")
    );
    assert_eq!(
        row.testcase_expectations[2].scope.as_deref(),
        Some("secret/phase/a")
    );
    assert!(row.unverified_expectations.is_empty());
    let message = &row.message_expectations[0];
    assert_eq!(message.scope.as_deref(), Some("secret/phase/a"));
    assert_eq!(message.testcase_ids, ["data/secret/phase/a"]);
    assert_eq!(message.needle, "desired diagnostic");
    let group = &row.group_score_expectations[0];
    assert_eq!(group.scope, "secret/phase");
    assert!(group.groups.is_empty());
    let patch = IcpcZip
        .parse(&zip(&[
            ("data/secret/phase/b.in", b"2"),
            ("data/secret/phase/b.ans", b"3"),
        ]))
        .unwrap();
    let merged = patch.merge_testcases(base.manifest).unwrap();
    let after = &merged.manifest.reference_submissions[0].testcase_expectations;
    assert_eq!(
        after[0].testcase_ids,
        [
            "data/sample/t",
            "data/secret/phase/a",
            "data/secret/phase/b"
        ]
    );
    assert_eq!(
        after[1].testcase_ids,
        ["data/secret/phase/a", "data/secret/phase/b"]
    );
    assert_eq!(after[2].testcase_ids, ["data/secret/phase/a"]);
}

#[test]
fn reference_group_score_selects_only_declared_aggregate_groups() {
    let package = IcpcZip
        .parse(&zip(&[
            (
                "problem.yaml",
                b"problem_format_version: 2025-09\nname: Groups\ntype: scoring\n",
            ),
            ("data/sample/a.in", b"1"),
            ("data/sample/a.ans", b"2"),
            ("data/secret/easy/test_group.yaml", b"max_score: 3\n"),
            ("data/secret/easy/nested/b.in", b"2"),
            ("data/secret/easy/nested/b.ans", b"3"),
            ("submissions/bench/source.py", b"print(2)"),
            (
                "submissions/submissions.yaml",
                br#"
bench:
  secret:
    score: 1.5
  'secret/*':
    score: [0, 1.5]
  secret/easy/nested:
    score: 0
  sample:
    score: 0
    judge_message: Sample diagnostic
"#,
            ),
        ]))
        .unwrap();
    let refs = &package.manifest.reference_submissions;
    assert_eq!(refs.len(), 1);
    let group = &refs[0].group_score_expectations;
    assert_eq!(group.len(), 4);
    let result = |scope: &str| group.iter().find(|r| r.scope == scope).unwrap();
    assert!(result("sample").groups.is_empty());
    assert!(result("secret/easy/nested").groups.is_empty());
    assert_eq!(result("secret").groups, ["data/secret"]);
    assert_eq!(result("secret/*").groups, ["data/secret/easy"]);
    assert_eq!(result("secret/*").expected_score.max, 1.5);
    assert!(refs[0].unverified_expectations.is_empty());
    let message = &refs[0].message_expectations[0];
    assert_eq!(message.scope.as_deref(), Some("sample"));
    assert_eq!(message.needle, "Sample diagnostic");
}

#[test]
fn modern_predefined_reference_directories_apply_full_case_rules() {
    use domjudge_problems::logic::CaseVerdict::{Ac, Rte, Tle, Wa};

    let files: &[(&str, &[u8])] = &[
        (
            "problem.yaml",
            b"problem_format_version: 2025-09\nname: Categories\n",
        ),
        ("data/sample/demo.in", b"1"),
        ("data/sample/demo.ans", b"2"),
        ("data/secret/hidden.in", b"3"),
        ("data/secret/hidden.ans", b"4"),
        ("submissions/accepted/model.py", b"print(2)"),
        ("submissions/rejected/fails.py", b"print(0)"),
        ("submissions/wrong_answer/bug.py", b"print(0)"),
        (
            "submissions/time_limit_exceeded/slow.py",
            b"while True: pass",
        ),
        ("submissions/run_time_error/crash.py", b"raise ValueError()"),
        (
            "submissions/brute_force/program/main.py",
            b"while True: pass",
        ),
        (
            "submissions/custom/tagged.py",
            b"# @EXPECTED_RESULTS@: WRONG-ANSWER",
        ),
        (
            "submissions/submissions.yaml",
            b"wrong_answer:\n  sample:\n    permitted: [AC]\n",
        ),
    ];
    let modern = IcpcZip.parse(&zip(files)).unwrap();
    let refs = &modern.manifest.reference_submissions;
    assert_eq!(refs.len(), 7);
    let any = &[Ac, Wa, Tle, Rte][..];
    for (category, permitted, required) in [
        ("accepted", &[Ac][..], any),
        ("rejected", any, &[Rte, Tle, Wa][..]),
        ("wrong_answer", &[Ac, Wa][..], &[Wa][..]),
        ("time_limit_exceeded", &[Ac, Tle][..], &[Tle][..]),
        ("run_time_error", &[Ac, Rte][..], &[Rte][..]),
        ("brute_force", &[Ac, Rte, Tle][..], &[Rte, Tle][..]),
    ] {
        let path_prefix = format!("submissions/{category}/");
        let row = refs
            .iter()
            .find(|r| r.path.starts_with(&path_prefix))
            .unwrap();
        assert!(row.expected_verdicts.is_empty(), "{category}");
        let rules = &row.testcase_expectations;
        assert_eq!(rules.len(), if category == "wrong_answer" { 2 } else { 1 });
        let global = &rules[0];
        assert_eq!(global.scope, None);
        assert_eq!(
            global.testcase_ids,
            ["data/sample/demo", "data/secret/hidden"]
        );
        assert_eq!(global.permitted.as_deref(), Some(permitted), "{category}");
        assert_eq!(global.required.as_deref(), Some(required), "{category}");
        if category == "wrong_answer" {
            assert_eq!(rules[1].scope.as_deref(), Some("sample"));
            assert_eq!(rules[1].testcase_ids, ["data/sample/demo"]);
            assert_eq!(rules[1].permitted.as_deref(), Some(&[Ac][..]));
        }
    }
    let custom = refs
        .iter()
        .find(|r| r.path == "submissions/custom/tagged.py")
        .unwrap();
    assert_eq!(custom.expected_verdicts, ["WRONG-ANSWER"]);
    assert!(custom.testcase_expectations.is_empty());

    let mut legacy = files.to_vec();
    legacy[0].1 = b"name: Legacy\n";
    let legacy = IcpcZip.parse(&zip(&legacy)).unwrap();
    let refs = &legacy.manifest.reference_submissions;
    assert_eq!(refs.len(), 5);
    let wrong_answer = refs
        .iter()
        .find(|r| r.path == "submissions/wrong_answer/bug.py")
        .unwrap();
    assert_eq!(wrong_answer.expected_verdicts, ["WRONG-ANSWER"]);
    assert!(wrong_answer.testcase_expectations.is_empty());
}

#[test]
fn modern_reference_judge_message_keeps_exact_needles_and_refreshes_scopes() {
    let base = IcpcZip
        .parse(&zip(&[
            (
                "problem.yaml",
                b"problem_format_version: 2025-09\nname: Messages\n",
            ),
            ("data/sample/x.in", b"1"),
            ("data/sample/x.ans", b"2"),
            ("data/secret/phase/a.in", b"1"),
            ("data/secret/phase/a.ans", b"2"),
            ("submissions/checks/program.py", b"print(2)"),
            ("submissions/nullonly/program.py", b"print(2)"),
            (
                "submissions/submissions.yaml",
                br#"
'checks/prog*':
  judge_message: "Second"
checks:
  judge_message: "  Mixed CASE \u4e2d\n "
  sample:
    judge_message: null
  'secret/p*':
    judge_message: ""
nullonly:
  judge_message: null
  sample:
    judge_message: null
"#,
            ),
        ]))
        .unwrap();
    let list = &base.manifest.reference_submissions;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].path, "submissions/checks/program.py");
    assert!(list[0].unverified_expectations.is_empty());
    assert_eq!(
        serde_json::to_value(&list[0].message_expectations).unwrap(),
        serde_json::json!([
            {"scope":null, "testcase_ids":["data/sample/x","data/secret/phase/a"], "needle":"  Mixed CASE 中\n "},
            {"scope":"secret/p*", "testcase_ids":["data/secret/phase/a"], "needle":""},
            {"scope":null, "testcase_ids":["data/sample/x","data/secret/phase/a"], "needle":"Second"}
        ])
    );

    let case_patch = IcpcZip
        .parse(&zip(&[
            ("data/secret/phase/b.in", b"3"),
            ("data/secret/phase/b.ans", b"4"),
        ]))
        .unwrap();
    let merged = case_patch.merge_testcases(base.manifest).unwrap();
    let messages = &merged.manifest.reference_submissions[0].message_expectations;
    assert_eq!(
        messages[0].testcase_ids,
        [
            "data/sample/x",
            "data/secret/phase/a",
            "data/secret/phase/b"
        ]
    );
    assert_eq!(
        messages[1].testcase_ids,
        ["data/secret/phase/a", "data/secret/phase/b"]
    );
    assert_eq!(messages[1].needle, "");
    assert_eq!(messages[2].testcase_ids, messages[0].testcase_ids);

    // Historical immutable manifests only recorded the unverified rule kind.
    let old = serde_json::from_value::<domjudge_problems::logic::ReferenceSubmission>(
        serde_json::json!({
            "path":"submissions/checks/program.py",
            "files":[],
            "expected_verdicts":[],
            "unverified_expectations":[{"scope":"secret","kind":"judge_message"}]
        }),
    )
    .unwrap();
    assert!(old.message_expectations.is_empty());
    assert_eq!(old.unverified_expectations.len(), 1);
}

#[test]
fn modern_reference_language_and_main_file_resolve_across_matching_selectors() {
    let files: &[(&str, &[u8])] = &[
        (
            "problem.yaml",
            b"problem_format_version: 2025-09\nname: Entrypoints\n",
        ),
        ("data/secret/a.in", b"1\n"),
        ("data/secret/a.ans", b"42\n"),
        (
            "submissions/checks/program/app/launch.py",
            b"from helper import answer\nprint(answer())\n",
        ),
        (
            "submissions/checks/program/app/helper.py",
            b"def answer():\n    return 42\n",
        ),
        ("submissions/accepted/simple.py", b"print(42)\n"),
        (
            "submissions/submissions.yaml",
            br#"
checks:
  language: python3
checks/program:
  main_file: app/launch.py
'checks/prog*':
  language: python3
  main_file: app/launch.py
accepted/simple.py:
  main_file: simple.py
"#,
        ),
    ];
    let package = IcpcZip.parse(&zip(files)).unwrap();
    let rows = &package.manifest.reference_submissions;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].path, "submissions/accepted/simple.py");
    assert_eq!(rows[0].language, None);
    assert_eq!(rows[0].main_file.as_deref(), Some("simple.py"));
    assert_eq!(rows[1].path, "submissions/checks/program");
    assert_eq!(rows[1].language.as_deref(), Some("python3"));
    assert_eq!(rows[1].main_file.as_deref(), Some("app/launch.py"));
    assert_eq!(rows[1].files.len(), 2);
    let immutable: Manifest =
        serde_json::from_slice(&package.blobs[&blob_key(&package.manifest_hash)]).unwrap();
    assert_eq!(
        immutable.reference_submissions[1].main_file.as_deref(),
        Some("app/launch.py")
    );

    let conflicting: [(&str, &[u8]); 2] = [
        (
            "language",
            b"checks: {language: python3}\nchecks/program: {language: python2}\n",
        ),
        (
            "main_file",
            b"checks: {main_file: app/launch.py}\nchecks/program: {main_file: app/helper.py}\n",
        ),
    ];
    for (field, metadata) in conflicting {
        let mut archive = files.to_vec();
        archive.last_mut().unwrap().1 = metadata;
        let error = IcpcZip.parse(&zip(&archive)).err().unwrap().to_string();
        assert!(
            error.contains(&format!("conflicting {field} values")),
            "{error}"
        );
        assert!(error.contains("checks/program"), "{error}");
    }

    let mut legacy = files.to_vec();
    legacy[0].1 = b"name: Legacy\n";
    let package = IcpcZip.parse(&zip(&legacy)).unwrap();
    let rows = &package.manifest.reference_submissions;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "submissions/accepted/simple.py");
    assert_eq!(rows[0].language, None);
    assert_eq!(rows[0].main_file, None);
}

#[test]
fn unsupported_modern_judging_types_cannot_import_as_ordinary_batch() {
    let parse = |metadata: &[u8]| {
        IcpcZip.parse(&zip(&[
            ("problem.yaml", metadata),
            ("data/secret/01.in", b"42\n"),
            ("data/secret/01.ans", b"42\n"),
        ]))
    };
    for kind in ["file-output", "submit-answer"] {
        for types in [kind.to_owned(), format!("[pass-fail, {kind}]")] {
            let meta = format!("problem_format_version: 2025-09\nname: Output\ntype: {types}\n");
            let error = parse(meta.as_bytes()).err().unwrap();
            assert_eq!(
                error.to_string(),
                format!("invalid problem package: 2025-09 {kind} judging is unsupported")
            );
        }
    }
    let unaffected: [(&[u8], &str); 3] = [
        (
            b"problem_format_version: 2025-09\nname: Batch\ntype: pass-fail\n",
            "default",
        ),
        (
            b"problem_format_version: 2025-09\nname: Interactive\ntype: interactive\n",
            "interactive",
        ),
        (
            b"problem_format_version: legacy\nname: Historical\ntype: file-output\n",
            "default",
        ),
    ];
    for (meta, expected) in unaffected {
        assert_eq!(parse(meta).unwrap().manifest.validation_mode, expected);
    }
}
