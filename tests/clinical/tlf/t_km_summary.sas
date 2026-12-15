/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_km_summary.sas
* Purpose  : Table 14.2.1 Kaplan-Meier summary of overall survival
* Input    : adam.adtte
* Output   : t_14_2_1.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_count.sas";
%include "macros/m_rtf.sas";

data tte;
  set adam.adtte;
  where paramcd = "OS" and ittfl = "Y";
run;

%m_count(data=tte, mvar=nall);

ods select none;
ods output quartiles=quart censoredsummary=censum;
proc lifetest data=tte method=km alphaqt=0.05;
  time aval * cnsr(1);
  strata trt01pn;
run;
ods select all;

data q;
  length rowlabel $60 cell $30;
  set quart;
  where percent in (25, 50, 75);
  select (percent);
    when (25) do; ord = 3; rowlabel = "25th percentile (95% CI)"; end;
    when (50) do; ord = 4; rowlabel = "Median (95% CI)"; end;
    when (75) do; ord = 5; rowlabel = "75th percentile (95% CI)"; end;
    otherwise;
  end;
  if missing(estimate) then cell = "NE";
  else cell = catx(" ", put(estimate, 6.1),
                   cats("(", put(lowerlimit, 6.1), ",", put(upperlimit, 6.1), ")"));
  keep trt01pn ord rowlabel cell;
run;

data c;
  length rowlabel $60 cell $30;
  set censum;
  where not missing(trt01pn);
  ord = 1; rowlabel = "Number of events (%)";
  cell = catx(" ", put(failed, 4.), cats("(", put(100 * failed / total, 5.1), ")"));
  output;
  ord = 2; rowlabel = "Number censored (%)";
  cell = catx(" ", put(censored, 4.), cats("(", put(100 * censored / total, 5.1), ")"));
  output;
  keep trt01pn ord rowlabel cell;
run;

data stats;
  set c q;
run;

proc sort data=stats;
  by ord rowlabel trt01pn;
run;

proc transpose data=stats out=wide(drop=_name_) prefix=col;
  by ord rowlabel;
  id trt01pn;
  var cell;
run;

%m_rtf_open(file=t_14_2_1, title=Table 14.2.1 Kaplan-Meier Summary of Overall Survival);

footnote1 j=l "NE = not estimable. N = &nall subjects in the intent-to-treat population.";

proc report data=wide nowd split="|";
  column ord rowlabel col1 col2 col3;
  define ord      / order noprint order=internal;
  define rowlabel / display "Statistic (days)";
  define col1     / display "&trt1";
  define col2     / display "&trt2";
  define col3     / display "&trt3";
  compute after ord;
    line " ";
  endcomp;
run;

%m_rtf_close(footnote=KM);
