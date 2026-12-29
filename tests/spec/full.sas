/* Synthetic program for the spec tests: é */
data spec_var;
input NAME $ TYPE $ @@;
datalines;
STUDYID char USUBJID char PARAMCD char PARAM char PARAMN num
AVAL num ADT num AVISIT char AVISITN num
;
run;
data window_lk;
input grp $ week target adylo adyhi @;
datalines;
LAB 4 29 2 42
LAB 8 57 43 70
;
run;
data window_check;
set raw_windows;
input grp $ week target adylo adyhi @;
run;
data param_lk;
infile datalines dlm='|';
input PARAMCD :$8. GRP :$8. PARAM :$40.;
datalines;
MARKA|LAB|Marker A (µg/L)
MARKB|LAB|Marker B
;
run;
data work_one;
set source(where=(PARAMCD in ("MARKA", "MARKB")));
if SCORE < BASE - 3 then output;
run;
data adxx;
set source(where=(PARAMCD in ("MARKA", "MARKB")));
avisitn = 10000 + 10 * week;
avisit = catx(" ", "Week", week);
keep STUDYID USUBJID PARAMCD PARAM PARAMN AVAL ADT AVISIT AVISITN;
run;
