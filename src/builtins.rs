//! Names and short descriptions of the SAS functions, CALL routines, procedures, statements, macro language
//! elements, automatic macro variables and formats that completion, hover and signature help use.

/// A function, CALL routine or macro function with its parameters.
///
/// A parameter that ends with `?` is optional, and a parameter that ends with `...` can be repeated.
pub struct Callable {
    pub name: &'static str,
    pub parameters: &'static [&'static str],
    pub description: &'static str,
}

impl Callable {
    /// Returns the signature, such as `SUBSTR(string, position <, length>)`.
    pub fn signature(&self) -> String {
        let mut text = format!("{}(", self.name.to_uppercase());
        let mut first = true;
        let mut optional = 0;
        for parameter in self.parameters {
            if let Some(name) = parameter.strip_suffix('?') {
                text.push_str(if first { "<" } else { " <, " });
                text.push_str(name);
                optional += 1;
            } else {
                if !first {
                    text.push_str(", ");
                }
                text.push_str(parameter);
            }
            first = false;
        }
        text.push_str(&">".repeat(optional));
        text.push(')');
        text
    }

    /// Returns the parameter labels without the optional and repetition markers.
    pub fn labels(&self) -> Vec<String> {
        self.parameters.iter().map(|parameter| parameter.trim_end_matches('?').to_string()).collect()
    }
}

/// A keyword with a short description.
pub struct Keyword {
    pub name: &'static str,
    pub description: &'static str,
}

macro_rules! callables {
    ($($name:literal ($($parameter:literal),*) $description:literal;)*) => {
        &[$(Callable { name: $name, parameters: &[$($parameter),*], description: $description }),*]
    };
}

macro_rules! keywords {
    ($($name:literal $description:literal;)*) => {
        &[$(Keyword { name: $name, description: $description }),*]
    };
}

/// DATA step functions.
pub static FUNCTIONS: &[Callable] = callables! {
    "abs" ("argument") "Returns the absolute value of a number.";
    "anyalpha" ("string", "start?") "Returns the position of the first letter in a string, or 0.";
    "anydigit" ("string", "start?") "Returns the position of the first digit in a string, or 0.";
    "anyspace" ("string", "start?") "Returns the position of the first white space character in a string, or 0.";
    "attrc" ("data-set-id", "attribute") "Returns the value of a character attribute of an open data set.";
    "attrn" ("data-set-id", "attribute") "Returns the value of a numeric attribute of an open data set, such as NLOBS.";
    "byte" ("n") "Returns the character with a code in the session encoding.";
    "cat" ("item...") "Concatenates values without removing blanks.";
    "cats" ("item...") "Concatenates values after removing leading and trailing blanks.";
    "catt" ("item...") "Concatenates values after removing trailing blanks.";
    "catx" ("delimiter", "item...") "Concatenates values after removing leading and trailing blanks and puts a delimiter between them.";
    "cdf" ("distribution", "quantile", "parameter...") "Returns the value of a cumulative distribution function.";
    "ceil" ("argument") "Returns the smallest integer that is greater than or equal to a number.";
    "char" ("string", "position") "Returns the character at a position of a string.";
    "choosec" ("index", "value...") "Returns the character value at an index of a list.";
    "choosen" ("index", "value...") "Returns the numeric value at an index of a list.";
    "close" ("data-set-id") "Closes a data set that OPEN opened.";
    "cmiss" ("argument...") "Returns the number of missing values among numeric and character arguments.";
    "coalesce" ("argument...") "Returns the first numeric value that is not missing.";
    "coalescec" ("argument...") "Returns the first character value that is not blank.";
    "comb" ("n", "r") "Returns the number of combinations of n items taken r at a time.";
    "compare" ("string-1", "string-2", "modifiers?") "Returns the position of the first difference between two strings, or 0.";
    "compbl" ("string") "Replaces runs of blanks in a string with one blank.";
    "compged" ("string-1", "string-2", "cutoff?", "modifiers?") "Returns the generalized edit distance between two strings.";
    "complev" ("string-1", "string-2", "cutoff?", "modifiers?") "Returns the Levenshtein edit distance between two strings.";
    "compress" ("string", "characters?", "modifiers?") "Removes characters from a string, by default the blanks.";
    "count" ("string", "substring", "modifiers?") "Returns the number of times a substring occurs in a string.";
    "countc" ("string", "characters", "modifiers?") "Returns the number of characters of a string that are in a list.";
    "countw" ("string", "delimiters?", "modifiers?") "Returns the number of words in a string.";
    "datdif" ("start", "end", "basis") "Returns the number of days between two dates by a day count basis.";
    "date" () "Returns the current date as a SAS date value.";
    "datepart" ("datetime") "Returns the date part of a datetime value.";
    "datetime" () "Returns the current date and time as a SAS datetime value.";
    "day" ("date") "Returns the day of the month of a date.";
    "dequote" ("string") "Removes the enclosing quotes of a string.";
    "dhms" ("date", "hour", "minute", "second") "Returns a datetime value from a date, hours, minutes and seconds.";
    "dif" ("argument") "Returns the difference between a value and its value in the previous call.";
    "dim" ("array", "dimension?") "Returns the number of elements of an array dimension.";
    "divide" ("numerator", "denominator") "Returns a quotient, with special missing values for division by zero.";
    "exist" ("member", "type?") "Returns 1 when a data set or another library member exists.";
    "exp" ("argument") "Returns e raised to a power.";
    "fact" ("n") "Returns the factorial of an integer.";
    "fetch" ("data-set-id", "option?") "Reads the next observation of an open data set into the data set data vector.";
    "fetchobs" ("data-set-id", "observation", "options?") "Reads an observation by number from an open data set.";
    "fexist" ("fileref") "Returns 1 when the file of a fileref exists.";
    "fileexist" ("path") "Returns 1 when a file or directory exists.";
    "filename" ("fileref", "path", "device?", "options?") "Assigns or clears a fileref and returns 0 on success.";
    "find" ("string", "substring", "modifiers?", "start?") "Returns the position of the first occurrence of a substring, or 0.";
    "findc" ("string", "characters", "modifiers?", "start?") "Returns the position of the first character of a string that is in a list, or 0.";
    "findw" ("string", "word", "delimiters?", "modifiers?", "start?") "Returns the position of a word in a string, or 0.";
    "first" ("string") "Returns the first character of a string.";
    "floor" ("argument") "Returns the largest integer that is less than or equal to a number.";
    "fuzz" ("argument") "Returns the nearest integer when a number is within 1E-12 of it.";
    "gamma" ("argument") "Returns the value of the gamma function.";
    "getvarc" ("data-set-id", "variable-number") "Returns the value of a character variable of the current observation of an open data set.";
    "getvarn" ("data-set-id", "variable-number") "Returns the value of a numeric variable of the current observation of an open data set.";
    "hbound" ("array", "dimension?") "Returns the upper bound of an array dimension.";
    "hms" ("hour", "minute", "second") "Returns a time value from hours, minutes and seconds.";
    "holiday" ("holiday", "year") "Returns the date of a holiday in a year.";
    "hour" ("time-or-datetime") "Returns the hour of a time or datetime value.";
    "htmlencode" ("string", "options?") "Encodes the characters of a string that have a meaning in HTML.";
    "ifc" ("condition", "true-value", "false-value", "missing-value?") "Returns one of two character values by a condition.";
    "ifn" ("condition", "true-value", "false-value", "missing-value?") "Returns one of two numeric values by a condition.";
    "index" ("string", "substring") "Returns the position of the first occurrence of a substring, or 0.";
    "indexc" ("string", "characters...") "Returns the position of the first character of a string that is in a list, or 0.";
    "indexw" ("string", "word", "delimiters?") "Returns the position of a word in a string, or 0.";
    "input" ("source", "informat") "Reads a value with an informat and returns the result.";
    "inputc" ("source", "informat", "width?") "Reads a character value with an informat named at run time.";
    "inputn" ("source", "informat", "width?", "decimals?") "Reads a numeric value with an informat named at run time.";
    "int" ("argument") "Returns the integer part of a number.";
    "intck" ("interval", "start", "end", "method?") "Returns the number of interval boundaries between two dates, times or datetimes.";
    "intnx" ("interval", "start", "increment", "alignment?") "Returns a date, time or datetime advanced by a number of intervals.";
    "juldate" ("date") "Returns the Julian date of a SAS date.";
    "lag" ("argument") "Returns the value of an argument in a previous call.";
    "largest" ("k", "value...") "Returns the kth largest value that is not missing.";
    "lbound" ("array", "dimension?") "Returns the lower bound of an array dimension.";
    "left" ("string") "Moves the leading blanks of a string to its end.";
    "length" ("string") "Returns the position of the last character of a string that is not blank, or 1 for a blank string.";
    "lengthc" ("string") "Returns the length of a string including trailing blanks.";
    "lengthm" ("string") "Returns the number of bytes allocated for a string.";
    "lengthn" ("string") "Returns the position of the last character that is not blank, or 0 for a blank string.";
    "lgamma" ("argument") "Returns the natural logarithm of the gamma function.";
    "libref" ("libref") "Returns 0 when a libref is assigned.";
    "log" ("argument") "Returns the natural logarithm of a number.";
    "log10" ("argument") "Returns the logarithm to base 10 of a number.";
    "log2" ("argument") "Returns the logarithm to base 2 of a number.";
    "logpdf" ("distribution", "quantile", "parameter...") "Returns the logarithm of a probability density or mass function.";
    "lowcase" ("string") "Converts the letters of a string to lower case.";
    "max" ("value...") "Returns the largest value that is not missing.";
    "md5" ("string") "Returns the MD5 digest of a string.";
    "mdy" ("month", "day", "year") "Returns a SAS date from a month, a day and a year.";
    "mean" ("value...") "Returns the arithmetic mean of the values that are not missing.";
    "median" ("value...") "Returns the median of the values that are not missing.";
    "min" ("value...") "Returns the smallest value that is not missing.";
    "minute" ("time-or-datetime") "Returns the minute of a time or datetime value.";
    "missing" ("argument") "Returns 1 when a numeric or character value is missing.";
    "mod" ("dividend", "divisor") "Returns the remainder of a division.";
    "monotonic" () "Returns the row number in a PROC SQL query. The function is not documented by SAS.";
    "month" ("date") "Returns the month of a date.";
    "n" ("value...") "Returns the number of values that are not missing.";
    "nliteral" ("string") "Returns a string as a name literal when it is not a valid SAS name.";
    "nmiss" ("value...") "Returns the number of missing numeric values.";
    "notalpha" ("string", "start?") "Returns the position of the first character that is not a letter, or 0.";
    "notdigit" ("string", "start?") "Returns the position of the first character that is not a digit, or 0.";
    "nwkdom" ("n", "weekday", "month", "year") "Returns the date of the nth occurrence of a weekday in a month.";
    "open" ("data-set", "mode?") "Opens a data set and returns its identifier, or 0.";
    "ordinal" ("k", "value...") "Returns the kth smallest value including missing values.";
    "pathname" ("fileref-or-libref", "type?") "Returns the physical name of a fileref or libref.";
    "pctl" ("percentage", "value...") "Returns a percentile of the values that are not missing.";
    "pdf" ("distribution", "quantile", "parameter...") "Returns the value of a probability density or mass function.";
    "perm" ("n", "r?") "Returns the number of permutations of n items taken r at a time.";
    "probnorm" ("x") "Returns the probability that a standard normal variable is less than x.";
    "propcase" ("string", "delimiters?") "Converts a string to proper case.";
    "prxchange" ("regular-expression", "times", "source") "Replaces the matches of a Perl regular expression.";
    "prxmatch" ("regular-expression", "source") "Returns the position of the first match of a Perl regular expression, or 0.";
    "prxparse" ("regular-expression") "Compiles a Perl regular expression and returns its identifier.";
    "prxposn" ("regular-expression-id", "capture-buffer", "source") "Returns the text of a capture buffer of the last match.";
    "put" ("source", "format") "Writes a value with a format and returns the character result.";
    "putc" ("source", "format", "width?") "Writes a character value with a format named at run time.";
    "putn" ("source", "format", "width?", "decimals?") "Writes a numeric value with a format named at run time.";
    "qtr" ("date") "Returns the quarter of the year of a date.";
    "quantile" ("distribution", "probability", "parameter...") "Returns the quantile of a distribution for a probability.";
    "quote" ("string", "character?") "Encloses a string in quotes and doubles the quotes inside it.";
    "rand" ("distribution", "parameter...") "Returns a random number from a distribution.";
    "range" ("value...") "Returns the difference between the largest and the smallest value.";
    "rank" ("character") "Returns the code of a character in the session encoding.";
    "ranuni" ("seed") "Returns a uniform random number. RAND('uniform') replaces it.";
    "repeat" ("string", "n") "Returns a string repeated n more times.";
    "resolve" ("string") "Resolves macro references in a string at run time.";
    "reverse" ("string") "Reverses the characters of a string.";
    "right" ("string") "Moves the trailing blanks of a string to its start.";
    "round" ("argument", "unit?") "Rounds a number to the nearest multiple of a unit.";
    "scan" ("string", "n", "delimiters?", "modifiers?") "Returns the nth word of a string.";
    "sdf" ("distribution", "quantile", "parameter...") "Returns the value of a survival function.";
    "second" ("time-or-datetime") "Returns the second of a time or datetime value.";
    "sha256" ("string") "Returns the SHA-256 digest of a string.";
    "sign" ("argument") "Returns -1, 0 or 1 by the sign of a number.";
    "sleep" ("time", "unit?") "Suspends execution for a time and returns the time slept.";
    "smallest" ("k", "value...") "Returns the kth smallest value that is not missing.";
    "soundex" ("string") "Returns the Soundex code of a string.";
    "spedis" ("query", "keyword") "Returns the spelling distance between two words.";
    "sqrt" ("argument") "Returns the square root of a number.";
    "std" ("value...") "Returns the standard deviation of the values that are not missing.";
    "strip" ("string") "Removes the leading and trailing blanks of a string.";
    "substr" ("string", "position", "length?") "Returns the part of a string that starts at a position.";
    "substrn" ("string", "position", "length?") "Returns the part of a string and accepts positions outside the string.";
    "sum" ("value...") "Returns the sum of the values that are not missing.";
    "symexist" ("macro-variable") "Returns 1 when a macro variable exists.";
    "symget" ("macro-variable") "Returns the value of a macro variable at run time.";
    "sysget" ("environment-variable") "Returns the value of an operating system environment variable.";
    "time" () "Returns the current time of day as a SAS time value.";
    "timepart" ("datetime") "Returns the time part of a datetime value.";
    "today" () "Returns the current date as a SAS date value.";
    "translate" ("string", "to", "from", "to-from...?") "Replaces characters of a string by a mapping.";
    "transtrn" ("string", "target", "replacement") "Replaces or removes every occurrence of a substring.";
    "tranwrd" ("string", "target", "replacement") "Replaces every occurrence of a substring.";
    "trim" ("string") "Removes the trailing blanks of a string.";
    "trimn" ("string") "Removes the trailing blanks of a string and returns an empty string for a blank string.";
    "upcase" ("string") "Converts the letters of a string to upper case.";
    "urldecode" ("string") "Decodes the percent escapes of a URL.";
    "urlencode" ("string") "Encodes the characters of a string that a URL cannot contain.";
    "uuidgen" ("max-warnings?", "binary-result?") "Returns a universally unique identifier.";
    "var" ("value...") "Returns the variance of the values that are not missing.";
    "varnum" ("data-set-id", "variable") "Returns the number of a variable in an open data set, or 0.";
    "verify" ("string", "characters...") "Returns the position of the first character that is not in a list, or 0.";
    "vformat" ("variable") "Returns the format of a variable.";
    "vlength" ("variable") "Returns the length of a variable.";
    "vname" ("variable") "Returns the name of a variable.";
    "vtype" ("variable") "Returns N for a numeric and C for a character variable.";
    "vvalue" ("variable") "Returns the formatted value of a variable.";
    "week" ("date", "descriptor?") "Returns the week number of a date.";
    "weekday" ("date") "Returns the day of the week of a date, 1 for Sunday.";
    "year" ("date") "Returns the year of a date.";
    "yrdif" ("start", "end", "basis?") "Returns the number of years between two dates.";
};

/// CALL routines.
pub static CALL_ROUTINES: &[Callable] = callables! {
    "catx" ("delimiter", "result", "item...") "Concatenates values with a delimiter into a variable.";
    "define" ("column", "attribute", "value") "Sets an attribute of a column in a COMPUTE block of PROC REPORT.";
    "execute" ("string") "Runs a string as SAS code after the DATA step ends.";
    "label" ("variable", "result") "Assigns the label of a variable to a character variable.";
    "missing" ("variable...") "Sets variables to missing values.";
    "prxchange" ("regular-expression-id", "times", "old", "new?") "Replaces the matches of a compiled Perl regular expression.";
    "scan" ("string", "n", "position", "length", "delimiters?", "modifiers?") "Returns the position and length of the nth word.";
    "sleep" ("time", "unit?") "Suspends execution for a time.";
    "sortc" ("variable...") "Sorts the values of character variables.";
    "sortn" ("variable...") "Sorts the values of numeric variables.";
    "streaminit" ("seed") "Sets the seed of the RAND function.";
    "symdel" ("macro-variable", "options?") "Deletes a macro variable.";
    "symput" ("macro-variable", "value") "Assigns a value to a macro variable.";
    "symputx" ("macro-variable", "value", "scope?") "Assigns a value without leading and trailing blanks to a macro variable.";
    "vname" ("variable", "result") "Assigns the name of a variable to a character variable.";
};

/// Macro functions.
pub static MACRO_FUNCTIONS: &[Callable] = callables! {
    "%bquote" ("text") "Masks special characters and unmatched quotes in resolved text.";
    "%cmpres" ("text") "Replaces runs of blanks with one blank and removes leading and trailing blanks.";
    "%datatyp" ("text") "Returns NUMERIC or CHAR.";
    "%eval" ("expression") "Evaluates an integer expression.";
    "%index" ("text", "substring") "Returns the position of the first occurrence of a substring, or 0.";
    "%left" ("text") "Removes leading blanks.";
    "%length" ("text") "Returns the number of characters.";
    "%lowcase" ("text") "Converts letters to lower case.";
    "%nrbquote" ("text") "Masks special characters, ampersands, percent signs and unmatched quotes in resolved text.";
    "%nrquote" ("text") "Masks special characters, ampersands and percent signs in resolved text.";
    "%nrstr" ("text") "Masks special characters, ampersands and percent signs when the macro is compiled.";
    "%qlowcase" ("text") "Converts letters to lower case and masks the result.";
    "%qscan" ("text", "n", "delimiters?") "Returns the nth word and masks the result.";
    "%qsubstr" ("text", "position", "length?") "Returns part of a text and masks the result.";
    "%qsysfunc" ("function(arguments)", "format?") "Calls a DATA step function and masks the result.";
    "%qupcase" ("text") "Converts letters to upper case and masks the result.";
    "%quote" ("text") "Masks special characters in resolved text.";
    "%scan" ("text", "n", "delimiters?") "Returns the nth word.";
    "%substr" ("text", "position", "length?") "Returns the part of a text that starts at a position.";
    "%superq" ("macro-variable") "Returns the value of a macro variable without resolving references in it.";
    "%str" ("text") "Masks special characters when the macro is compiled.";
    "%symexist" ("macro-variable") "Returns 1 when a macro variable exists.";
    "%symglobl" ("macro-variable") "Returns 1 when a macro variable is global.";
    "%symlocal" ("macro-variable") "Returns 1 when a macro variable is local.";
    "%sysevalf" ("expression", "conversion?") "Evaluates a floating point expression.";
    "%sysfunc" ("function(arguments)", "format?") "Calls a DATA step function.";
    "%sysget" ("environment-variable") "Returns the value of an environment variable.";
    "%sysprod" ("product") "Returns 1 when a SAS product is licensed.";
    "%trim" ("text") "Removes trailing blanks.";
    "%unquote" ("text") "Removes the masking of a text.";
    "%upcase" ("text") "Converts letters to upper case.";
    "%verify" ("text", "characters") "Returns the position of the first character that is not in a list, or 0.";
};

/// Macro statements.
pub static MACRO_STATEMENTS: &[Keyword] = keywords! {
    "%abort" "Stops the macro and the SAS session or job, depending on the options.";
    "%by" "Gives the increment of an iterative %DO loop.";
    "%copy" "Copies a stored compiled macro.";
    "%display" "Displays a macro window.";
    "%do" "Starts a %DO group, an iterative %DO loop or a %DO %WHILE or %DO %UNTIL loop.";
    "%else" "Starts the alternative of a %IF statement.";
    "%end" "Ends a %DO group.";
    "%global" "Creates global macro variables.";
    "%goto" "Jumps to a macro label.";
    "%if" "Runs code when a macro expression is true.";
    "%include" "Includes SAS code from a file or catalog entry.";
    "%input" "Reads a line from the terminal into macro variables.";
    "%let" "Assigns a value to a macro variable.";
    "%local" "Creates macro variables that are local to the macro.";
    "%macro" "Starts a macro definition.";
    "%mend" "Ends a macro definition.";
    "%put" "Writes text and macro variable values to the log.";
    "%return" "Leaves the macro.";
    "%symdel" "Deletes global macro variables.";
    "%syscall" "Calls a CALL routine.";
    "%sysexec" "Runs an operating system command.";
    "%syslput" "Creates a macro variable in a remote session.";
    "%sysmacdelete" "Deletes a compiled macro.";
    "%sysmstoreclear" "Closes the stored compiled macro catalog.";
    "%sysrput" "Assigns a value from a remote session to a macro variable of the client session.";
    "%then" "Starts the consequence of a %IF statement.";
    "%to" "Gives the stop value of an iterative %DO loop.";
    "%until" "Gives the condition that ends a %DO %UNTIL loop.";
    "%while" "Gives the condition of a %DO %WHILE loop.";
    "%window" "Defines a macro window.";
};

/// Automatic macro variables.
pub static AUTOMATIC_MACRO_VARIABLES: &[Keyword] = keywords! {
    "sqlexitcode" "The highest return code of the PROC SQL statements of the step.";
    "sqlobs" "The number of rows that the last PROC SQL statement processed.";
    "sqloops" "The number of iterations of the inner loop of the last PROC SQL statement.";
    "sqlrc" "The return code of the last PROC SQL statement.";
    "sqlxmsg" "The message of the last pass-through statement of PROC SQL.";
    "sqlxrc" "The return code of the last pass-through statement of PROC SQL.";
    "syscc" "The current condition code of the session.";
    "sysdate" "The date when the session started, in DATE7. format.";
    "sysdate9" "The date when the session started, in DATE9. format.";
    "sysday" "The day of the week when the session started.";
    "sysdsn" "The library and member of the last data set that was created, in two fields.";
    "sysencoding" "The encoding of the session.";
    "syserr" "The return code of the last DATA or PROC step.";
    "syserrortext" "The text of the last error message.";
    "sysfilrc" "The return code of the last FILENAME statement.";
    "syshostname" "The host name of the computer that runs the session.";
    "sysindex" "The number of macros that started to run in the session.";
    "sysjobid" "The process or job identifier of the session.";
    "syslast" "The name of the last data set that was created.";
    "syslibrc" "The return code of the last LIBNAME statement.";
    "sysmacroname" "The name of the macro that runs.";
    "sysnobs" "The number of observations of the last data set that was closed.";
    "sysparm" "The value of the SYSPARM system option.";
    "syspbuff" "The parameter values of a macro defined with the PARMBUFF option.";
    "sysprocessid" "The identifier of the current SAS process.";
    "sysprocname" "The name of the procedure or DATA step that runs.";
    "sysrc" "The return code of the last operating system command.";
    "sysscp" "The operating system family, such as WIN or LIN X64.";
    "sysscpl" "The name of the operating system.";
    "syssite" "The site number of the SAS license.";
    "systime" "The time when the session started.";
    "sysuserid" "The user identifier of the session.";
    "sysver" "The release of SAS, such as 9.4.";
    "sysvlong" "The release and maintenance level of SAS.";
    "syswarningtext" "The text of the last warning message.";
};

/// Procedures.
pub static PROCEDURES: &[Keyword] = keywords! {
    "anova" "Analysis of variance for balanced designs.";
    "append" "Adds the observations of one data set to the end of another.";
    "arima" "ARIMA modeling and forecasting of time series.";
    "boxplot" "Box plots of grouped data.";
    "calis" "Structural equation modeling.";
    "cas" "Runs CASL code and CAS actions.";
    "casutil" "Loads, saves and drops tables in CAS.";
    "catalog" "Manages the entries of SAS catalogs.";
    "chart" "Character bar charts, pie charts and block charts.";
    "cluster" "Hierarchical cluster analysis.";
    "compare" "Compares two data sets.";
    "contents" "Describes the variables and attributes of data sets.";
    "copy" "Copies library members.";
    "corr" "Correlation coefficients.";
    "cport" "Writes library members to a transport file.";
    "datasets" "Manages library members and modifies variable attributes.";
    "delete" "Deletes data sets.";
    "ds2" "Runs DS2 programs.";
    "export" "Writes a data set to an external file.";
    "factor" "Factor analysis.";
    "fastclus" "K-means cluster analysis.";
    "fcmp" "Defines functions and CALL routines in the DATA step language.";
    "fedsql" "Runs FedSQL queries.";
    "format" "Defines formats and informats.";
    "freq" "Frequency and cross tabulation tables.";
    "genmod" "Generalized linear models.";
    "glimmix" "Generalized linear mixed models.";
    "glm" "General linear models.";
    "glmselect" "Model selection for linear models.";
    "gplot" "Plots of SAS/GRAPH.";
    "hpforest" "Random forest models.";
    "hpsplit" "Decision trees.";
    "http" "Sends HTTP requests.";
    "iml" "Matrix programming.";
    "import" "Reads an external file into a data set.";
    "json" "Writes JSON output.";
    "lifetest" "Nonparametric survival analysis.";
    "logistic" "Logistic regression.";
    "lua" "Runs Lua code.";
    "means" "Descriptive statistics.";
    "mixed" "Linear mixed models.";
    "mcmc" "Bayesian analysis by Markov chain Monte Carlo.";
    "model" "Systems of nonlinear equations and simulation.";
    "nlin" "Nonlinear regression.";
    "nlmixed" "Nonlinear mixed models.";
    "npar1way" "Nonparametric tests for location and scale.";
    "optmodel" "Optimization modeling.";
    "options" "Lists the values of system options.";
    "phreg" "Cox proportional hazards regression.";
    "plot" "Character plots.";
    "princomp" "Principal component analysis.";
    "print" "Prints the observations of a data set.";
    "printto" "Redirects the log and the output to files.";
    "pwencode" "Encodes a password.";
    "python" "Runs Python code.";
    "rank" "Ranks the values of variables.";
    "reg" "Linear regression.";
    "report" "Detail and summary reports.";
    "rsubmit" "Runs code in a remote session.";
    "score" "Scores data with coefficients.";
    "sgpanel" "Panels of statistical graphics.";
    "sgplot" "Statistical graphics.";
    "sgrender" "Renders a graph template.";
    "sgscatter" "Scatter plot matrices.";
    "sort" "Sorts the observations of a data set.";
    "sql" "Runs SQL queries and statements.";
    "standard" "Standardizes variables.";
    "stdize" "Standardizes variables by several methods.";
    "summary" "Descriptive statistics without printed output by default.";
    "surveyselect" "Samples observations.";
    "tabulate" "Tables of descriptive statistics.";
    "template" "Defines templates for ODS output.";
    "timeseries" "Accumulates and analyzes time series.";
    "transpose" "Turns observations into variables and variables into observations.";
    "tree" "Draws dendrograms and cuts cluster trees.";
    "ttest" "T tests.";
    "univariate" "Descriptive statistics, distributions and plots of variables.";
};

/// The names of the procedures of SAS 9.4 and SAS Viya that have no description in `PROCEDURES` or repeat one of
/// it, in alphabetical order. The list is curated and can miss a procedure, which the option table of `procedures.rs`
/// or the `procedures` setting adds.
pub static PROCEDURE_NAMES: &[&str] = &[
    "access",
    "acecas",
    "aceclus",
    "adaptivereg",
    "anom",
    "anova",
    "apploc",
    "arboretum",
    "arima",
    "assess",
    "assoc",
    "astore",
    "authlib",
    "autoreg",
    "bchoice",
    "bglimm",
    "binning",
    "bnet",
    "bom",
    "boolrule",
    "boxplot",
    "build",
    "calendar",
    "calis",
    "cancorr",
    "candisc",
    "capability",
    "cardinality",
    "cas",
    "casutil",
    "catalog",
    "catmod",
    "causalgraph",
    "causalmed",
    "causaltrt",
    "ccopula",
    "cdisc",
    "ceconometrics",
    "chart",
    "chmm",
    "cimport",
    "clp",
    "cluster",
    "cntselect",
    "compare",
    "compile",
    "computab",
    "contents",
    "convert",
    "copula",
    "copy",
    "corr",
    "corresp",
    "countreg",
    "cpanel",
    "cpm",
    "cport",
    "cqlim",
    "cspatialreg",
    "cusum",
    "cv2view",
    "dataexport",
    "datasets",
    "datasource",
    "datekeys",
    "db2ext",
    "db2util",
    "dbcstab",
    "dbload",
    "delete",
    "discrim",
    "display",
    "distance",
    "dmdb",
    "dmine",
    "dmneurl",
    "dmreg",
    "dmsplit",
    "dmvq",
    "document",
    "dqlocguess",
    "dqmatch",
    "dqscheme",
    "ds2",
    "dtree",
    "entropy",
    "esm",
    "expand",
    "explode",
    "export",
    "factex",
    "factmac",
    "factor",
    "fastclus",
    "fcmp",
    "fedsql",
    "fmm",
    "fmtc2itm",
    "fontreg",
    "forecast",
    "forest",
    "format",
    "forms",
    "freq",
    "freqtab",
    "fsbrowse",
    "fsedit",
    "fsletter",
    "fslist",
    "fsview",
    "g3d",
    "g3grid",
    "ga",
    "gam",
    "gampl",
    "ganno",
    "gantt",
    "gareabar",
    "gbarline",
    "gchart",
    "gcontour",
    "gdevice",
    "gee",
    "genmod",
    "genselect",
    "geocode",
    "gfont",
    "ginside",
    "gkpi",
    "glimmix",
    "glm",
    "glmmod",
    "glmpower",
    "glmselect",
    "gmap",
    "gmm",
    "goptions",
    "gplot",
    "gproject",
    "gradar",
    "gradboost",
    "greduce",
    "gremove",
    "greplay",
    "groovy",
    "gslide",
    "gtile",
    "gvarclus",
    "hadoop",
    "hdmd",
    "holdout",
    "hp4score",
    "hpbin",
    "hpbnet",
    "hpcandisc",
    "hpcdm",
    "hpclus",
    "hpcorr",
    "hpcountreg",
    "hpdmdb",
    "hpds2",
    "hpf",
    "hpfdiagnose",
    "hpfengine",
    "hpfesmspec",
    "hpfevents",
    "hpfmm",
    "hpforest",
    "hpfreconcile",
    "hpgenselect",
    "hpimpute",
    "hplmixed",
    "hplogistic",
    "hpmixed",
    "hpneural",
    "hpnlmod",
    "hppanel",
    "hppls",
    "hpprincomp",
    "hpqlim",
    "hpquantselect",
    "hpreduce",
    "hpreg",
    "hpsample",
    "hpseverity",
    "hpsplit",
    "hpsummary",
    "hpsvm",
    "hptmine",
    "hptmscore",
    "http",
    "ica",
    "iclifetest",
    "icphreg",
    "iml",
    "import",
    "imstat",
    "infomaps",
    "intpoint",
    "iomoperate",
    "irt",
    "ishikawa",
    "javainfo",
    "json",
    "kclus",
    "kde",
    "kpca",
    "krige2d",
    "lasr",
    "lattice",
    "lifereg",
    "lifetest",
    "lightgradboost",
    "lmixed",
    "loan",
    "loess",
    "logistic",
    "logselect",
    "lp",
    "lua",
    "macontrol",
    "mapimport",
    "mcmc",
    "mdc",
    "mddb",
    "mds",
    "mdsummary",
    "mdsumstat",
    "means",
    "metadata",
    "metalib",
    "metaoperate",
    "mi",
    "mianalyze",
    "migrate",
    "mixed",
    "modeclus",
    "model",
    "modelmatrix",
    "multtest",
    "mvpdiagnose",
    "mvpmodel",
    "mvpmonitor",
    "mwpca",
    "nested",
    "netdraw",
    "netflow",
    "network",
    "neural",
    "nlin",
    "nlmixed",
    "nlmod",
    "nlp",
    "nnet",
    "npar1way",
    "odsdoc",
    "odslist",
    "odstable",
    "odstext",
    "olap",
    "optex",
    "optgraph",
    "options",
    "optload",
    "optlp",
    "optlso",
    "optmilp",
    "optmodel",
    "optnet",
    "optqp",
    "optsave",
    "orthoreg",
    "panel",
    "pareto",
    "partition",
    "pca",
    "pdlreg",
    "phreg",
    "phselect",
    "plan",
    "plm",
    "plot",
    "pls",
    "pmenu",
    "power",
    "presenv",
    "princomp",
    "prinqual",
    "print",
    "printto",
    "probit",
    "proto",
    "prtdef",
    "prtexp",
    "psmatch",
    "pwencode",
    "python",
    "qdevice",
    "qlim",
    "qtrselect",
    "quantlife",
    "quantreg",
    "quantselect",
    "rank",
    "raret",
    "reg",
    "registry",
    "regselect",
    "reliability",
    "report",
    "robustreg",
    "rpca",
    "rsreg",
    "rulegen",
    "s3",
    "sandwich",
    "scaproc",
    "score",
    "seqdesign",
    "seqtest",
    "sequence",
    "severity",
    "sgdesign",
    "sgmap",
    "sgpanel",
    "sgpie",
    "sgplot",
    "sgrender",
    "sgscatter",
    "shewhart",
    "sim2d",
    "similarity",
    "simlin",
    "simnormal",
    "soap",
    "som",
    "sort",
    "source",
    "spdo",
    "spectra",
    "split",
    "spp",
    "sql",
    "sqoop",
    "ssm",
    "standard",
    "statespace",
    "stdize",
    "stdrate",
    "stepdisc",
    "stream",
    "summary",
    "surveyfreq",
    "surveyimpute",
    "surveylogistic",
    "surveymeans",
    "surveyphreg",
    "surveyreg",
    "surveyselect",
    "svm",
    "svmachine",
    "syslin",
    "tabulate",
    "taxonomy",
    "template",
    "textmine",
    "timedata",
    "timeid",
    "timeplot",
    "timeseries",
    "tmine",
    "tmodel",
    "tmscore",
    "tpspline",
    "transpose",
    "transreg",
    "trantab",
    "tree",
    "treeboost",
    "treesplit",
    "tscsreg",
    "tsmodel",
    "tsne",
    "tsrecon",
    "tsselectlag",
    "ttest",
    "ucm",
    "univariate",
    "varclus",
    "varcomp",
    "varimpute",
    "variogram",
    "varmax",
    "varreduce",
    "vasmp",
    "x11",
    "x12",
    "x13",
    "xsl",
];

/// The autocall macros that SAS supplies, without the percent sign.
pub static AUTOCALL_MACROS: &[&str] = &[
    "annomac",
    "cmpres",
    "compstor",
    "datatyp",
    "ds2csv",
    "kcmpres",
    "kindex",
    "kleft",
    "klength",
    "klowcase",
    "kscan",
    "ksubstr",
    "ktrim",
    "kupcase",
    "kverify",
    "left",
    "lowcase",
    "maptargets",
    "qcmpres",
    "qkcmpres",
    "qkleft",
    "qklowcase",
    "qkscan",
    "qksubstr",
    "qktrim",
    "qkupcase",
    "qleft",
    "qlowcase",
    "qtrim",
    "sganno",
    "sysmacexec",
    "sysmacexist",
    "sysmexecdepth",
    "sysrc",
    "trim",
    "tslit",
    "verify",
];

/// Returns true when SAS has a procedure with a name, ignoring letter case.
pub fn is_procedure(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    PROCEDURE_NAMES.binary_search(&name.as_str()).is_ok() || keyword(PROCEDURES, &name).is_some()
}

/// Statements of the DATA step.
pub static DATA_STEP_STATEMENTS: &[Keyword] = keywords! {
    "abort" "Stops the DATA step and optionally the session.";
    "array" "Defines an array of variables.";
    "attrib" "Sets the length, format, informat and label of variables.";
    "by" "Processes the observations in groups and sets FIRST. and LAST. variables.";
    "call" "Calls a CALL routine.";
    "cards" "Starts in-stream data lines.";
    "continue" "Skips to the next iteration of a DO loop.";
    "datalines" "Starts in-stream data lines.";
    "declare" "Declares a component object such as a hash object.";
    "delete" "Stops processing the current observation without writing it.";
    "do" "Starts a DO group or loop.";
    "drop" "Leaves variables out of the output data sets.";
    "else" "Starts the alternative of an IF statement.";
    "end" "Ends a DO group or a SELECT group.";
    "file" "Sets the output file of PUT statements.";
    "format" "Associates formats with variables.";
    "goto" "Jumps to a statement label.";
    "if" "Runs a statement when a condition is true, or keeps only the observations that meet a condition.";
    "infile" "Sets the input file of INPUT statements.";
    "informat" "Associates informats with variables.";
    "input" "Reads values from input lines into variables.";
    "keep" "Writes only the listed variables to the output data sets.";
    "label" "Assigns labels to variables.";
    "leave" "Leaves a DO loop or a SELECT group.";
    "length" "Sets the number of bytes of variables.";
    "link" "Jumps to a statement label and comes back at the next RETURN.";
    "merge" "Joins observations of several data sets.";
    "modify" "Changes a data set in place.";
    "otherwise" "Runs a statement when no WHEN expression of a SELECT group matches.";
    "output" "Writes the current observation to data sets.";
    "put" "Writes values to the log or to the file of the FILE statement.";
    "putlog" "Writes a message to the log.";
    "rename" "Renames variables in the output data sets.";
    "retain" "Keeps the values of variables from one iteration to the next.";
    "return" "Ends the iteration, or returns to the statement after a LINK.";
    "select" "Starts a SELECT group.";
    "set" "Reads observations from data sets.";
    "stop" "Stops the DATA step.";
    "update" "Applies transactions to a master data set.";
    "when" "Gives the values of a branch of a SELECT group.";
    "where" "Selects observations from input data sets before they are read.";
};

/// Statements that most procedures accept.
pub static PROCEDURE_STATEMENTS: &[Keyword] = keywords! {
    "by" "Processes the observations in groups.";
    "class" "Names the classification variables.";
    "freq" "Names a variable whose value is the frequency of each observation.";
    "id" "Names the variables that identify observations.";
    "model" "Specifies the dependent and independent variables of a model.";
    "output" "Writes statistics to a data set.";
    "tables" "Requests frequency or cross tabulation tables.";
    "var" "Names the analysis variables.";
    "weight" "Names a variable whose value weights each observation.";
    "where" "Selects the observations to process.";
};

/// Global statements.
pub static GLOBAL_STATEMENTS: &[Keyword] = keywords! {
    "data" "Starts a DATA step.";
    "dm" "Runs a display manager command.";
    "endsas" "Ends the SAS session.";
    "filename" "Assigns a fileref to a file, directory or other source.";
    "footnote" "Sets a footnote line of the output.";
    "libname" "Assigns a libref to a library.";
    "missing" "Declares characters that represent special missing values in input data.";
    "ods" "Controls the Output Delivery System.";
    "options" "Sets system options.";
    "proc" "Starts a procedure step.";
    "quit" "Ends a procedure that runs statements one at a time, such as PROC SQL.";
    "run" "Runs the preceding step.";
    "sasfile" "Loads a data set into memory.";
    "systask" "Runs an operating system command asynchronously.";
    "title" "Sets a title line of the output.";
    "x" "Runs an operating system command.";
};

/// Formats and informats.
pub static FORMATS: &[Keyword] = keywords! {
    "$" "Writes or reads standard character data.";
    "$base64x" "Converts character data to and from Base64.";
    "$char" "Writes or reads character data and keeps leading blanks.";
    "$hex" "Writes or reads character data as hexadecimal digits.";
    "$quote" "Writes character data in double quotes.";
    "$upcase" "Writes character data in upper case.";
    "$varying" "Writes or reads character data of varying length.";
    "anydtdte" "Reads dates in many forms.";
    "anydtdtm" "Reads datetime values in many forms.";
    "best" "Writes numbers in the format that shows the most precision in the width.";
    "binary" "Writes numbers as binary digits.";
    "comma" "Writes numbers with commas between groups of three digits.";
    "date" "Writes dates in the form ddMONyy or ddMONyyyy.";
    "datetime" "Writes datetime values in the form ddMONyyyy:hh:mm:ss.";
    "ddmmyy" "Writes dates in the form dd/mm/yy or dd/mm/yyyy.";
    "dollar" "Writes numbers with a dollar sign, commas and a decimal point.";
    "dtdate" "Writes the date part of datetime values in the form ddMONyyyy.";
    "e" "Writes numbers in scientific notation.";
    "f" "Writes or reads standard numeric data.";
    "hhmm" "Writes times in the form hh:mm.";
    "hex" "Writes numbers as hexadecimal digits.";
    "mmddyy" "Writes dates in the form mm/dd/yy or mm/dd/yyyy.";
    "monyy" "Writes dates in the form MONyy or MONyyyy.";
    "nlnum" "Writes numbers by the conventions of the locale.";
    "percent" "Writes numbers as percentages.";
    "qtr" "Writes the quarter of dates.";
    "time" "Writes times in the form hh:mm:ss.";
    "tod" "Writes the time part of datetime values.";
    "weekdate" "Writes dates in the form day-of-week, month-name dd, yyyy.";
    "worddate" "Writes dates in the form month-name dd, yyyy.";
    "words" "Writes numbers as words.";
    "year" "Writes the year of dates.";
    "yymmdd" "Writes dates in the form yy-mm-dd or yyyy-mm-dd.";
    "yymmddn" "Writes dates in the form yymmdd or yyyymmdd.";
    "yymon" "Writes dates in the form yyyyMON.";
    "z" "Writes numbers with leading zeros.";
};

/// Returns the function with a name, ignoring letter case.
pub fn function(name: &str) -> Option<&'static Callable> {
    FUNCTIONS.iter().find(|function| function.name.eq_ignore_ascii_case(name))
}

/// Returns the CALL routine with a name, ignoring letter case.
pub fn call_routine(name: &str) -> Option<&'static Callable> {
    CALL_ROUTINES.iter().find(|routine| routine.name.eq_ignore_ascii_case(name))
}

/// Returns the macro function with a name such as `%scan`, ignoring letter case.
pub fn macro_function(name: &str) -> Option<&'static Callable> {
    MACRO_FUNCTIONS.iter().find(|function| function.name.eq_ignore_ascii_case(name))
}

/// Returns true for the functions and statements of the macro language, such as `sysfunc` and `put`, from a name
/// without its `%`.
pub fn is_macro_keyword(name: &str) -> bool {
    let name = format!("%{name}");
    macro_function(&name).is_some() || keyword(MACRO_STATEMENTS, &name).is_some()
}

/// Returns true for the macros that SAS supplies, from a lower-case name without its `%`.
pub fn is_sas_macro(name: &str) -> bool {
    is_macro_keyword(name) || AUTOCALL_MACROS.contains(&name)
}

/// Returns the keyword with a name in a list, ignoring letter case.
pub fn keyword(list: &'static [Keyword], name: &str) -> Option<&'static Keyword> {
    list.iter().find(|keyword| keyword.name.eq_ignore_ascii_case(name))
}

/// The variables of common SASHELP data sets.
pub const SASHELP_TABLES: [(&str, &[&str]); 9] = [
    ("air", &["DATE", "AIR"]),
    (
        "cars",
        &[
            "Make",
            "Model",
            "Type",
            "Origin",
            "DriveTrain",
            "MSRP",
            "Invoice",
            "EngineSize",
            "Cylinders",
            "Horsepower",
            "MPG_City",
            "MPG_Highway",
            "Weight",
            "Wheelbase",
            "Length",
        ],
    ),
    ("class", &["Name", "Sex", "Age", "Height", "Weight"]),
    ("fish", &["Species", "Weight", "Length1", "Length2", "Length3", "Height", "Width"]),
    (
        "heart",
        &[
            "Status",
            "DeathCause",
            "AgeCHDdiag",
            "Sex",
            "AgeAtStart",
            "Height",
            "Weight",
            "Diastolic",
            "Systolic",
            "MRW",
            "Smoking",
            "AgeAtDeath",
            "Cholesterol",
            "Chol_Status",
            "BP_Status",
            "Weight_Status",
            "Smoking_Status",
        ],
    ),
    ("iris", &["Species", "SepalLength", "SepalWidth", "PetalLength", "PetalWidth"]),
    (
        "prdsale",
        &["ACTUAL", "PREDICT", "COUNTRY", "REGION", "DIVISION", "PRODTYPE", "PRODUCT", "QUARTER", "YEAR", "MONTH"],
    ),
    ("shoes", &["Region", "Product", "Subsidiary", "Stores", "Sales", "Inventory", "Returns"]),
    ("stocks", &["Stock", "Date", "Open", "High", "Low", "Close", "Volume", "AdjClose"]),
];

/// Returns the variables of a SASHELP data set from its lower-case two-level name.
pub fn sashelp_columns(name: &str) -> Option<&'static [&'static str]> {
    let member = name.strip_prefix("sashelp.")?;
    SASHELP_TABLES.iter().find(|(table, _)| *table == member).map(|(_, columns)| *columns)
}

#[cfg(test)]
mod tests {
    use super::{FUNCTIONS, function};

    #[test]
    fn builds_signatures_with_optional_parameters() {
        assert_eq!(function("SUBSTR").unwrap().signature(), "SUBSTR(string, position <, length>)");
        assert_eq!(function("today").unwrap().signature(), "TODAY()");
        assert_eq!(function("compged").unwrap().signature(), "COMPGED(string-1, string-2 <, cutoff <, modifiers>>)");
    }

    #[test]
    fn lists_functions_in_alphabetical_order() {
        let names: Vec<_> = FUNCTIONS.iter().map(|function| function.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }
}
