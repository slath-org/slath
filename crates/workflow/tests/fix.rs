// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! `slath ci lint --fix`: what it changes in a file, and that the scripts
//! do the same as before when real shells run them.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::process::Command;

use slath_workflow::expr::{Env, Function, Object, Value};
use slath_workflow::step::Action;
use slath_workflow::{Options, fix, parse};

/// A workflow with this text as its only step, from line 6.
fn with_step(step: &str) -> String {
    format!("on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n{step}")
}

fn unchanged(text: &str) {
    let fixed = fix(text);
    assert_eq!((fixed.text.as_str(), fixed.expressions), (text, 0));
}

#[test]
fn conf_ci_07_fix_writes_what_a_person_would() {
    let before = with_step(
        "      # Greets.
      - run: echo ${{ github.head_ref }} # not code
      - name: Many
        env:
          # Kept.
          HEAD_REF: other
        run: |
          echo '${{ github.head_ref }}' 'a ${{github.head_ref}}'

            echo \"${{ steps.build.outputs.tag }} ${{ github.sha }}\"
          echo \"${{ env.HOME_PAGE }} ${{ github.ref == 'a: b' && 1 }}\"
",
    );
    let after = with_step(
        "      # Greets.
      - env:
          HEAD_REF: ${{ github.head_ref }}
        run: echo ${HEAD_REF} # not code
      - name: Many
        env:
          # Kept.
          HEAD_REF_2: ${{ github.head_ref }}
          STEPS_BUILD_TAG: ${{ steps.build.outputs.tag }}
          RUN_SHA: ${{ github.sha }}
          VALUE: '${{ github.ref == ''a: b'' && 1 }}'
          HEAD_REF: other
        run: |
          echo \"${HEAD_REF_2}\" 'a '\"${HEAD_REF_2}\"''

            echo \"${STEPS_BUILD_TAG} ${RUN_SHA}\"
          echo \"${HOME_PAGE} ${VALUE}\"
",
    );
    let fixed = fix(&before);
    assert_eq!(fixed.text, after);
    assert_eq!(fixed.expressions, 7);
    let parsed = parse(&fixed.text, &Options::default());
    assert!(parsed.workflow.is_some(), "{:?}", parsed.problems);
    unchanged(&after);
}

#[test]
fn conf_ci_07_fix_works_however_the_yaml_is_written() {
    for (before, after) in [
        (
            "      - {run: 'echo ${{ github.sha }}'}\n",
            "      - {env: {RUN_SHA: '${{ github.sha }}'}, run: 'echo ${RUN_SHA}'}\n",
        ),
        (
            "      - env: {A: 1}\n        run: \"echo ${{ github.sha }}\"\n",
            "      - env: {RUN_SHA: '${{ github.sha }}', A: 1}\n        run: \"echo ${RUN_SHA}\"\n",
        ),
        (
            "      - run: >-\n          echo\n          ${{ github.sha }}\n",
            "      - env:\n          RUN_SHA: ${{ github.sha }}\n        run: >-\n          echo\n          ${RUN_SHA}\n",
        ),
        (
            "      -\n        run: |\r\n          echo ${{ github.sha }}\r\n",
            "      -\n        env:\r\n          RUN_SHA: ${{ github.sha }}\r\n        run: |\r\n          echo ${RUN_SHA}\r\n",
        ),
        (
            "      - run: echo ü ${{ env.A }}\n",
            "      - run: echo ü ${A}\n",
        ),
    ] {
        assert_eq!(fix(&with_step(before)).text, with_step(after));
    }
}

#[test]
fn conf_ci_07_fix_leaves_alone_what_it_is_not_sure_of() {
    for step in [
        // Another language, or a script that stands in two steps.
        "      - {shell: python, run: 'print(\"${{ github.sha }}\")'}\n",
        "      - &s\n        run: echo ${{ github.sha }}\n      - *s\n",
        // `env` belongs to others, too, or isn't a mapping.
        "      - {env: &e {A: 1}, run: x}\n      - {env: *e, run: 'echo ${{ github.sha }}'}\n",
        "      - {env: '${{ x }}', run: 'echo ${{ github.sha }}'}\n",
        // The script or the step's own `env` changes the value.
        "      - run: A=2; echo ${{ env.A }}\n",
        "      - {env: {A: 1}, run: 'echo ${{ env.A || 2 }}'}\n",
        // Mistakes stay for the person to see.
        "      - run: echo ${{ githb.sha }}\n",
        "      - run: echo ${{ github.sha\n",
        "      - uses: actions/checkout@v6\n",
    ] {
        unchanged(&with_step(step));
    }
    unchanged("not: [yaml");
    unchanged("");
    let python = "on: push\ndefaults: {run: {shell: python}}\njobs:\n  a:\n    steps:\n";
    unchanged(&format!(
        "{python}      - run: print(${{{{ github.sha }}}})\n"
    ));
    // One expression that has to stay doesn't keep the others.
    let some =
        "      - run: |\n          ${{ inputs.command }}\n          echo ${{ github.sha }}\n";
    let fixed = fix(&with_step(some));
    assert_eq!(fixed.expressions, 1);
    assert!(
        fixed
            .text
            .contains("          ${{ inputs.command }}\n          echo ${RUN_SHA}\n")
    );
}

/// Every name in every context has the same value.
struct Everywhere<'v>(&'v str);

impl Env for Everywhere<'_> {
    fn context(&self, _: &str) -> Value {
        let value = Value::from(self.0);
        ["head_ref", "a"]
            .map(|name| (name, value.clone()))
            .into_iter()
            .collect::<Object>()
            .into()
    }
    fn call(&self, _: Function, _: &[Value]) -> Result<Value, String> {
        Err("no functions here".into())
    }
}

/// What a shell prints for a script.
fn run(shell: &str, script: &str, env: &[(String, String)]) -> String {
    let directory = tempfile::tempdir().unwrap();
    let out = Command::new(shell)
        .args(["-e", "-c", script])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .envs(env.iter().cloned())
        .current_dir(directory.path())
        .output()
        .unwrap();
    let left = std::fs::read_dir(directory.path()).unwrap().count();
    assert_eq!(left, 0, "{script} wrote a file with {env:?}");
    assert!(out.status.success(), "{script}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

const SCRIPTS: [&str; 9] = [
    "echo @ \"a @\" 'it is @' b@c",
    "x=@\necho \"$x\" '@'\"@\"",
    "echo \"$(printf '%s|' @ '@' \"@\")\"",
    "cat <<END\nit's '@' \"@\"\nEND\necho @",
    "if [ \"@\" = one ]; then echo '@'; else echo no; fi",
    "case \"@\" in\n  one) echo @ ;;\n  *) echo other '@' ;;\nesac",
    "for x in @ 2; do printf '<%s>' \"$x\"; done # don't @",
    "echo \"`printf %s '@'`\" \\\n  @",
    "f() { printf '%s,' \"$@\"; }\nf @ '@' -x=@",
];

/// The script after the fix, and its variables with this value.
fn fixed_step(script: &str, value: &str) -> (String, Vec<(String, String)>) {
    let lines = script.lines().map(|line| format!("          {line}\n"));
    let step = format!("      - run: |\n{}", lines.collect::<String>());
    let fixed = fix(&with_step(&step));
    let parsed = parse(&fixed.text, &Options::default());
    let workflow = parsed
        .workflow
        .unwrap_or_else(|| panic!("{:?}", parsed.problems));
    let step = &workflow.jobs[0].steps[0];
    let Action::Run { script, .. } = &step.action else {
        panic!("not a script")
    };
    let env = step.env.iter().map(|(name, template)| {
        let value = template.evaluate(&Everywhere(value)).unwrap();
        (name.clone(), value.to_text().to_string())
    });
    (script.clone(), env.collect())
}

#[test]
fn conf_ci_07_fix_scripts_do_the_same_as_before() {
    for script in SCRIPTS {
        // `$@` is the shell's own.
        let script = script.replace("$@", "$*");
        for value in ["one", "two words", "v1.2-x/y_z", ""] {
            // `x=two words` runs `words`, which is what the fix prevents.
            if script.starts_with("x=@") && value.contains(' ') {
                continue;
            }
            let expression = script.replace('@', "${{ github.head_ref }}");
            let (fixed, env) = fixed_step(&expression, value);
            for shell in ["bash", "sh"] {
                let before = run(shell, &script.replace('@', value), &[]);
                assert_eq!(run(shell, &fixed, &env), before, "{fixed}");
            }
        }
    }
}

#[test]
fn conf_ci_07_fix_values_never_run_as_code() {
    for script in SCRIPTS {
        let script = script.replace("$@", "$*");
        let expression = script.replace('@', "${{ github.head_ref }}");
        for value in [
            "$(touch hacked)",
            "`touch hacked`",
            "\"; touch hacked; \"",
            "'; touch hacked; '",
            "a\ntouch hacked\n",
            "\nEND\ntouch hacked\n",
            "x) touch hacked ;; esac #",
            "& touch hacked | touch hacked >hacked",
        ] {
            let (fixed, env) = fixed_step(&expression, value);
            for shell in ["bash", "sh"] {
                let out = run(shell, &fixed, &env);
                assert!(!out.is_empty(), "{fixed}");
            }
        }
    }
}
