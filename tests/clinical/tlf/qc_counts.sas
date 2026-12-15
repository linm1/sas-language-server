/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/qc_counts.sas
* Purpose  : Independent QC of population and event counts used in the tables
* Input    : sdtm.dm sdtm.ae adam.adsl adam.adae
* Output   : work.qc
*****************************************************************************/

%include "setup.sas";
%include "macros/m_count.sas";
%include "macros/m_util.sas";

%macro qcpair(name=, left=, right=);
  %m_count(data=&left, mvar=qcl);
  %m_count(data=&right, mvar=qcr);

  data one;
    length check $40 result $8;
    check = "&name";
    left  = &qcl;
    right = &qcr;
    if left = right then result = "MATCH";
    else result = "DIFF";
  run;

  proc append base=qc data=one force;
  run;
%mend qcpair;

%qcpair(name=Randomised subjects, left=sdtm.dm(where=(armcd ne "SCRNFAIL")),
        right=adam.adsl);
%qcpair(name=Subjects with AE, left=sdtm.ae, right=adam.adae);

data _null_;
  set qc end=eof;
  if result = "DIFF" then ndiff + 1;
  if eof then call symputx("ndiff", ndiff);
run;

%if &ndiff > 0 %then %do;
  %put NOTE: QC found &ndiff differences.;
%end;

%if %sysevalf(&ndiff = 0) %then %do;
  %put NOTE: QC counts agree.;
%end;

proc print data=qc noobs;
  title "QC of subject counts for &studyid";
run;

title;
