/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/l_ae_listing.sas
* Purpose  : Listing 16.2.7 Adverse events
* Input    : adam.adae
* Output   : l_16_2_7.rtf
*****************************************************************************/

%include "setup.sas";

data lst;
  length subj $40 period $30 flags $10 term $300;
  set adam.adae;
  where saffl = "Y";
  subj   = catx(" / ", usubjid, put(age, 3.), sex);
  period = catx(" - ", coalescec(aestdtc, "UNK"), coalescec(aeendtc, "ONGOING"));
  term   = catx(" / ", aebodsys, aedecod, aeterm);
  if aeser = "Y" then flags = "S";
  if trtemfl = "Y" then flags = catx(",", flags, "TE");
run;

proc sort data=lst;
  by trt01an usubjid astdt aeseq;
run;

data lst;
  set lst;
  by trt01an usubjid;
  retain pageno 0 nrow 0;
  nrow + 1;
  if first.trt01an or nrow > 15 then do;
    pageno + 1;
    nrow = 1;
  end;
run;

ods escapechar = "^";
options orientation=landscape;
ods rtf file="&outpath/l_16_2_7.rtf" style=journal bodytitle;

title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
title2 j=c "Listing 16.2.7 Adverse Events";
title3 j=c "Safety Population";
footnote1 j=l "S = serious, TE = treatment emergent. Data cutoff &cutdtc..";

proc report data=lst nowd split="|" style(report)={width=100% fontsize=8pt};
  column pageno trt01an subj term period astdy aesevn relgr1 aeout flags;
  define pageno  / order noprint order=internal;
  define trt01an / order "Treatment" format=trtfmt. order=internal;
  define subj    / order "Subject /|Age / Sex" style(column)={cellwidth=15%};
  define term    / display "SOC / PT / Reported Term" style(column)={cellwidth=28%};
  define period  / display "Start - End";
  define astdy   / display "Study|Day";
  define aesevn  / display "Severity" format=sevf.;
  define relgr1  / display "Related" format=8.;
  define aeout   / display "Outcome";
  define flags   / display "Flags";

  break after pageno / page;

  compute before _page_ / style={just=l};
    line "Safety population listing";
  endcomp;
run;

ods rtf close;
title;
footnote;
