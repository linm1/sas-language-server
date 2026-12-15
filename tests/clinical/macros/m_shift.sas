/*****************************************************************************
* Macro    : m_shift
* Purpose  : Baseline versus worst post-baseline shift counts for one parameter
*****************************************************************************/

%macro m_shift(data=, param=, out=, debug=N);
  proc sql noprint;
    create table _shift as
      select trt01an, paramcd, bnrind, anrind, count(distinct usubjid) as nsubj
      from &data
      where paramcd = "&param" and anl01fl = "Y"
      group by trt01an, paramcd, bnrind, anrind
      order by trt01an, paramcd, bnrind, anrind;
  quit;

  proc transpose data=_shift out=&out(drop=_name_) prefix=post_;
    by trt01an paramcd bnrind;
    id anrind;
    var nsubj;
  run;

  %if &debug = Y %then %do;
    proc print data=&out;
      title "Shift counts for &param";
    run;
    title;
  %end;
%mend m_shift;
