//! The names that the `RENAME=` options of inputs give. SAS applies KEEP= and DROP=, then RENAME=, then WHERE= to a
//! data set that it reads, so a `WHERE=` and the statements of the step name the variables as RENAME= names them. A
//! new name is not the variable of that name in a workbook.

use std::ops::Range;

use super::{Options, Parser, Program};

impl Parser {
    /// Leaves the constants of the step that ends unchecked when their variable is a new name of an input of the step,
    /// or can be one because a `RENAME=` does not show its names.
    pub(super) fn end_step(&mut self) {
        for constant in &mut self.program.constants[self.first_constant..] {
            constant.unchecked |= self.hides_names || self.new_names.contains(&constant.variable);
        }
        self.clear_step();
    }

    /// Starts a new step without looking at the constants of the current one.
    pub(super) fn clear_step(&mut self) {
        self.new_names.clear();
        self.hides_names = false;
        self.data_step = false;
        self.first_constant = self.program.constants.len();
    }
}

/// The `WHERE=` of an input.
pub(super) struct InputCondition {
    /// The bytes of the expression.
    clause: Range<usize>,
    /// The old and new names of the `RENAME=`.
    rename: Vec<(String, String)>,
    /// True when the `RENAME=` hides its names.
    unknown: bool,
}

impl InputCondition {
    /// Returns the condition of the options of an input.
    pub(super) fn new(clause: Range<usize>, options: &Options) -> Self {
        Self { clause, rename: options.rename.clone(), unknown: options.rename_unknown }
    }

    /// Replaces a new name with the name that the data set has.
    fn restore(&self, name: &mut String) {
        if let Some((old, _)) = self.rename.iter().find(|(_, new)| new == name) {
            name.clone_from(old);
        }
    }

    /// Gives the variables and constants of the expression the names that the data set has. They are removed when those
    /// names are unknown.
    pub(super) fn apply(&self, program: &mut Program) {
        let inside = |byte: usize| self.clause.contains(&byte);
        if self.unknown {
            program.constants.retain(|constant| !inside(constant.start));
            for read in &mut program.reads {
                read.options.variables.retain(|name| !inside(name.start));
            }
            return;
        }
        for constant in program.constants.iter_mut().filter(|constant| inside(constant.start)) {
            // The name that is restored is a variable of the data set.
            self.restore(&mut constant.variable);
            constant.unchecked = false;
        }
        for name in program.reads.iter_mut().flat_map(|read| &mut read.options.variables) {
            if inside(name.start) {
                self.restore(&mut name.text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::read;

    /// Returns the names that the data set options of the inputs check, and the variable of each constant.
    fn checked(text: &str) -> (Vec<String>, Vec<String>) {
        let program = read(text);
        let variables = program.reads.iter().flat_map(|read| &read.options.variables);
        let constants = program.constants.iter().map(|constant| constant.variable.clone());
        (variables.map(|name| name.text.clone()).collect(), constants.collect())
    }

    /// A program for each place that reads a data set, with `{}` in the place of its options.
    const INPUTS: [&str; 5] = [
        "data a; set clin.dm({}); run;",
        "data a; merge clin.dm({}) clin.ae; run;",
        "proc print data=clin.dm({}); run;",
        "proc sql; select * from clin.dm({}); quit;",
        "proc sql; select * from clin.ae a, clin.dm({}) b; quit;",
    ];

    #[test]
    fn gives_the_variables_of_a_where_option_the_names_before_rename() {
        for input in INPUTS {
            for options in
                ["rename=(flag=newflag) where=(newflag='BAD')", "where=(newflag='BAD') rename=(flag=newflag)"]
            {
                let text = input.replace("{}", options);
                let (variables, constants) = checked(&text);
                assert_eq!(variables, ["flag", "flag"], "{text}");
                assert_eq!(constants, ["flag"], "{text}");
            }
        }
    }

    #[test]
    fn renames_each_name_once_when_two_variables_change_places() {
        let text = "data a; set clin.dm(rename=(x=y y=x) where=(x='1' and y='2')); run;";
        assert_eq!(checked(text).1, ["y", "x"]);
    }

    #[test]
    fn leaves_a_where_option_unchecked_when_rename_hides_its_names() {
        for input in INPUTS {
            for rename in ["rename=(&old=newflag)", "rename=&list", "rename=(x1-x3=y1-y3)", "rename=(x='newflag'n)"] {
                let text = input.replace("{}", &format!("{rename} where=(newflag='BAD')"));
                assert_eq!(checked(&text), (vec![], vec![]), "{text}");
            }
        }
    }

    /// Returns the variables of the constants that the rules check.
    fn compared(text: &str) -> Vec<String> {
        let constants = read(text).constants.into_iter().filter(|constant| !constant.unchecked);
        constants.map(|constant| constant.variable).collect()
    }

    #[test]
    fn leaves_the_new_names_of_an_input_unchecked_in_its_step() {
        let rename = "rename=(result=flag)";
        for text in [
            format!("data a; set clin.dm(drop=flag {rename}); if flag='B'; run;"),
            format!("data a; if flag='B'; set &ds({rename}); run;"),
            format!("proc print data=clin.dm({rename}); where flag='B'; run;"),
            format!("proc print data=&ds({rename}); where flag='B'; run;"),
            format!("data a; set clin.dm({rename}); where flag='B';"),
            "data a; set clin.dm(drop=flag rename=(&old=flag)); if flag='B' then x=1; run;".to_string(),
        ] {
            assert_eq!(compared(&text), [""; 0], "{text}");
        }
        for text in [
            format!("data a; set clin.dm({rename}); run; data b; set clin.dm; if flag='B'; run;"),
            format!("proc print data=clin.dm({rename}); proc print data=clin.dm; where flag='B'; run;"),
            "data a; set clin.ae(rename=(x=y)) clin.dm(where=(flag='B')); run;".to_string(),
            "data a; set clin.ae(rename=(x=flag)) clin.dm(where=(flag='B')); run;".to_string(),
            "data a; set clin.ae(rename=(&o=n)) clin.dm(where=(flag='B')); run;".to_string(),
        ] {
            assert_eq!(compared(&text), ["flag"], "{text}");
        }
    }

    #[test]
    fn leaves_qualified_and_unqualified_constants_unchecked_when_rename_hides_its_names() {
        for rename in ["&old=flag", "result='flag'n", "x1-x3=y1-y3"] {
            for condition in ["flag='B'", "a.flag='B'"] {
                for text in [
                    format!("data a; set clin.dm(rename=({rename})); if {condition}; run;"),
                    format!("proc print data=clin.dm(rename=({rename})); where {condition}; run;"),
                    format!("data a; set %ds()(rename=({rename})); if {condition}; run;"),
                    format!("proc print data=%ds()(rename=({rename})); where {condition}; run;"),
                    format!("data a; set clin.dm%sfx(rename=({rename})); if {condition}; run;"),
                    format!("proc print data=clin.dm%sfx(rename=({rename})); where {condition}; run;"),
                    format!("data a; set clin.dm%sfx()(rename=({rename})); if {condition}; run;"),
                    format!("proc print data=clin.dm%sfx()(rename=({rename})); where {condition}; run;"),
                    format!("proc sql; select * from clin.dm%sfx()(rename=({rename})) a where {condition}; quit;"),
                    format!("proc sql; select * from clin.dm(rename=({rename})) a where {condition}; quit;"),
                    format!("proc sql; select * from clin.dm(rename=({rename})) as &al where {condition}; quit;"),
                    format!("proc sql; select * from &ds(rename=({rename})) where {condition}; quit;"),
                    format!("proc sql; select * from &ds(rename=({rename})) a where {condition}; quit;"),
                    format!("proc sql; select * from clin.dm%sfx(rename=({rename})) a where {condition}; quit;"),
                    format!("proc sql; select * from %ds()(rename=({rename})) where {condition}; quit;"),
                ] {
                    assert_eq!(compared(&text), [""; 0], "{text}");
                }
            }
        }
        let output = "proc sql; create table t(rename=(x='y'n)) as select * from &ds where flag='B'; quit;";
        assert_eq!(compared(output), ["flag"]);
    }

    #[test]
    fn takes_a_name_literal_in_rename_as_names_that_are_unknown() {
        for rename in ["result='flag'n", "result=\"flag\"n", "result='FLAG'N", "'result'n=flag"] {
            for text in [
                format!("data a; set clin.dm(drop=flag rename=({rename})); if flag='B' then x=1; run;"),
                format!("proc print data=clin.dm(drop=flag rename=({rename})); where flag='B'; run;"),
                format!("proc sql; select * from clin.dm(drop=flag rename=({rename})) where flag='B'; quit;"),
            ] {
                assert_eq!(compared(&text), [""; 0], "{text}");
            }
        }
        for text in [
            "data a; set clin.dm(drop=flag); if flag='B'; run;",
            "data a; set clin.ae(rename=(x='y'n)) clin.dm(where=(flag='B')); run;",
            "data a; set clin.ae(rename=(x='y'n)); run; data b; set clin.dm; if flag='B'; run;",
            "proc sql; select * from clin.dm where flag='B'; quit;",
        ] {
            assert_eq!(compared(text), ["flag"], "{text}");
        }
    }

    #[test]
    fn leaves_the_names_of_an_output_or_a_step_unknown_when_rename_holds_a_name_literal() {
        let step = |text: &str| read(text).steps.remove(0);
        let output = step("data adxx(rename=(result='flag'n)); set clin.dm; run;");
        assert!(output.outputs[0].options.rename_unknown);
        assert!(!output.unnamed_rename_unknown);
        assert!(step("data adxx; set clin.dm; rename result='flag'n; run;").rename_unknown);
    }

    #[test]
    fn renames_the_constants_of_an_input_that_no_name_resolves() {
        let text = "data a; set &ds(rename=(flag=newflag) where=(newflag='BAD')); run;";
        assert_eq!(checked(text).1, ["flag"]);
    }

    #[test]
    fn keeps_the_names_of_a_where_option_of_an_output_and_of_a_statement() {
        for text in [
            "data adxx(rename=(flag=newflag) where=(newflag='BAD')); run;",
            "proc sort data=clin.dm out=adxx(rename=(flag=newflag) where=(newflag='BAD')); run;",
            "proc sql; create table adxx(rename=(flag=newflag) where=(newflag='BAD')) as select * from clin.dm; quit;",
            "data a; set clin.dm(rename=(flag=newflag)); if newflag='BAD'; run;",
        ] {
            assert_eq!(checked(text).1, ["newflag"], "{text}");
        }
    }
}
