/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/mh.sas
* Purpose  : SDTM MH
* Input    : raw.medhist sdtm.dm
* Output   : sdtm.mh
*****************************************************************************/

%include "setup.sas";

proc sort data=raw.medhist out=mh0;
  by subjid mhbodsys mhdecod mhstdtc;
run;

proc sort data=sdtm.dm out=dmkey(keep=subjid usubjid);
  by subjid;
run;

data mh1;
  length studyid $12 domain $2 mhcat $30;
  merge mh0(in=a) dmkey(in=b);
  by subjid;
  if a and b;
  studyid = "&studyid";
  domain  = "MH";
  mhcat   = "GENERAL MEDICAL HISTORY";
  mhterm  = strip(upcase(mhterm));
  if not missing(mhterm);
run;

proc sort data=mh1;
  by usubjid mhbodsys mhdecod mhstdtc;
run;

data sdtm.mh(label="Medical History");
  set mh1;
  by usubjid;
  retain mhseq;
  if first.usubjid then mhseq = 0;
  mhseq + 1;
  keep studyid domain usubjid mhseq mhterm mhdecod mhcat mhbodsys mhstdtc;
run;
