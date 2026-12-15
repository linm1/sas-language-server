/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/l_lab_abnormal.sas
* Purpose  : Listing 16.2.9 Laboratory values outside the reference range
* Input    : adam.adlb
* Output   : l_16_2_9.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_rtf.sas";
%include "macros/m_util.sas";

data abn;
  length range $30 flag $4 result $20;
  set adam.adlb;
  where saffl = "Y" and anrind in ("LOW" "HIGH");
  range  = catx(" - ", put(anrlo, best8.), put(anrhi, best8.));
  result = strip(put(aval, best12.));
  if anrind = "HIGH" then flag = "H";
  else flag = "L";
  if n(aval, anrhi) = 2 and aval > 3 * anrhi then flag = "HH";
run;

proc sort data=abn;
  by trt01an usubjid paramcd adt;
run;

data abn;
  set abn;
  by trt01an usubjid paramcd;
  retain page 1 line 0;
  line + 1;
  if line > 18 then do;
    page + 1;
    line = 1;
  end;
  if first.paramcd then shown = param;
  else shown = " ";
run;

%m_nobs(data=abn, mvar=nabn);

%macro labrep;
  %if &nabn > 0 %then %do;
    proc report data=abn nowd split="|" style(report)={width=100%};
      column page trt01an usubjid shown avisit adt ady result range flag;
      define page    / order noprint order=internal;
      define trt01an / order "Treatment" format=trtfmt. order=internal;
      define usubjid / order "Subject";
      define shown   / display "Parameter";
      define avisit  / display "Visit";
      define adt     / display "Date" format=date9.;
      define ady     / display "Study|Day";
      define result  / display "Result";
      define range   / display "Reference|Range";
      define flag    / display "Flag";
      break after page / page;
      compute flag;
        if flag = "HH" then call define(_row_, "style", "style={fontweight=bold}");
      endcomp;
    run;
  %end;
  %else %do;
    %put NOTE: No abnormal laboratory values to list.;
  %end;
%mend labrep;

%m_rtf_open(file=l_16_2_9, title=Listing 16.2.9 Abnormal Laboratory Values);
footnote1 j=l "H = above, L = below, HH = above 3 x upper limit. N = &nabn records.";

%labrep;

%m_rtf_close;
