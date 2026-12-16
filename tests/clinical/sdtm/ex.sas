/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/ex.sas
* Purpose  : SDTM EX
* Input    : raw.expo raw.rand sdtm.dm
* Output   : sdtm.ex
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";

proc sort data=raw.expo out=ex0;
  by subjid visitnum exstdtc;
run;

proc sort data=sdtm.dm out=dmkey(keep=subjid usubjid rfstdtc armcd);
  by subjid;
run;

data ex1;
  length studyid $12 domain $2 extrt $20 exdosfrm exdosfrq $10 exroute $10 epoch $10;
  merge ex0(in=inex) dmkey(in=indm);
  by subjid;
  if inex and indm;

  studyid  = "&studyid";
  domain   = "EX";
  exdosfrm = "TABLET";
  exdosfrq = "QD";
  exroute  = "ORAL";
  epoch    = "TREATMENT";
  if armcd = "PBO" then extrt = "PLACEBO";
  else extrt = "XYZ";

  %m_dtc2dt(dtc=rfstdtc, dt=rfstdt);
  %m_dtc2dt(dtc=exstdtc, dt=exstdt);
  %m_dtc2dt(dtc=exendtc, dt=exendt);

  if missing(exstdt) then goto nodays;
  exstdy = exstdt - rfstdt + (exstdt >= rfstdt);
  if not missing(exendt) then exendy = exendt - rfstdt + (exendt >= rfstdt);

nodays:
  output;
  drop rfstdt exstdt exendt armcd;
run;

proc sort data=ex1;
  by usubjid exstdtc visitnum;
run;

data sdtm.ex(label="Exposure");
  set ex1;
  by usubjid exstdtc;
  retain exseq;
  if first.usubjid then exseq = 0;
  exseq + 1;
  if not first.exstdtc then
    put "NOTE: More than one dosing record on one day for " usubjid= exstdtc=;
  keep studyid domain usubjid exseq extrt exdose exdosu exdosfrm exdosfrq exroute
       exadj visitnum visit epoch exstdtc exendtc exstdy exendy;
run;

proc means data=sdtm.ex noprint nway;
  class extrt;
  var exdose;
  output out=exsum(drop=_type_ _freq_) n=nrec sum=totdose;
run;

proc print data=exsum noobs;
  title "EX record check for study &studyid";
run;

title;
