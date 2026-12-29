//! The names that the `WHERE=` of an input uses. SAS applies KEEP= and DROP=, then RENAME=, then WHERE= to a data set
//! that it reads, so a `WHERE=` names the variables as RENAME= names them.

use std::ops::Range;

use super::{Options, Program};

/// The `WHERE=` of an input that has a `RENAME=` beside it.
pub(super) struct InputCondition {
    /// The bytes of the expression.
    clause: Range<usize>,
    /// The old and new names of the `RENAME=`.
    rename: Vec<(String, String)>,
    /// True when the `RENAME=` hides its names.
    unknown: bool,
}

impl InputCondition {
    /// Returns the condition of the options of an input, or none when they rename nothing.
    pub(super) fn new(clause: Range<usize>, options: &Options) -> Option<Self> {
        let renames = options.rename_unknown || !options.rename.is_empty();
        renames.then(|| Self { clause, rename: options.rename.clone(), unknown: options.rename_unknown })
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
            self.restore(&mut constant.variable);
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
            for rename in ["rename=(&old=newflag)", "rename=&list", "rename=(x1-x3=y1-y3)"] {
                let text = input.replace("{}", &format!("{rename} where=(newflag='BAD')"));
                assert_eq!(checked(&text), (vec![], vec![]), "{text}");
            }
        }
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
