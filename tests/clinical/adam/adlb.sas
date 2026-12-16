/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/adlb.sas
* Purpose  : ADaM ADLB with baseline, change from baseline and worst value
* Input    : adam.adsl sdtm.lb
* Output   : adam.adlb
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_util.sas";

proc format;
  value $paramn
    "ALT"   = "1"
    "AST"   = "2"
    "BILI"  = "3"
    "CREAT" = "4"
    "GLUC"  = "5"
    "HGB"   = "6"
    other   = "99";
run;

proc sql;
  create table adlb0 as
    select s.studyid, s.usubjid, s.trt01a, s.trt01an, s.trtsdt, s.trtedt, s.saffl,
           l.lbtestcd, l.lbtest, l.lbstresn, l.lbstresu, l.lbstnrlo, l.lbstnrhi,
           l.lbnrind, l.lbblfl, l.visit, l.visitnum, l.lbdtc, l.lbseq
    from adam.adsl as s
         inner join sdtm.lb as l
         on s.usubjid = l.usubjid
    where s.saffl = "Y" and l.lbstresn is not missing
    order by s.usubjid, l.lbtestcd, l.visitnum, l.lbdtc;
quit;

data adlb1;
  length paramcd $8 param $60 avisit $20 anrind $8 ablfl $1;
  set adlb0;
  paramcd = lbtestcd;
  param   = catx(" ", lbtest, cats("(", lbstresu, ")"));
  paramn  = input(put(paramcd, $paramn.), 8.);
  aval    = lbstresn;
  anrlo   = lbstnrlo;
  anrhi   = lbstnrhi;
  anrind  = lbnrind;
  ablfl   = lbblfl;
  if ablfl = "Y" then do;
    avisit  = "Baseline";
    avisitn = 0;
  end;
  else do;
    avisit  = propcase(visit);
    avisitn = visitnum;
  end;
  %m_dtc2dt(dtc=lbdtc, dt=adt);
  if n(adt, trtsdt) = 2 then ady = adt - trtsdt + (adt >= trtsdt);
run;

data baseline(keep=usubjid paramcd base bnrind);
  set adlb1;
  where ablfl = "Y";
  base   = aval;
  bnrind = anrind;
run;

proc sort data=baseline nodupkey;
  by usubjid paramcd;
run;

proc sort data=adlb1;
  by usubjid paramcd visitnum lbdtc;
run;

data adlb2;
  merge adlb1(in=a) baseline(in=b);
  by usubjid paramcd;
  if a;
  if b and ady > 1 then do;
    chg = aval - base;
    if base ne 0 then pchg = 100 * chg / base;
  end;
run;

/* Worst post-baseline record: largest distance outside the reference range */
data post;
  set adlb2;
  where ady > 1;
  dist = 0;
  if n(aval, anrhi) = 2 and aval > anrhi then dist = (aval - anrhi) / anrhi;
  else if n(aval, anrlo) = 2 and aval < anrlo and anrlo > 0 then dist = (anrlo - aval) / anrlo;
  keep usubjid paramcd lbseq dist adt;
run;

proc sort data=post;
  by usubjid paramcd descending dist adt;
run;

data worst(keep=usubjid lbseq anl01fl);
  set post;
  by usubjid paramcd;
  if first.paramcd;
  length anl01fl $1;
  anl01fl = "Y";
run;

proc sort data=worst;
  by usubjid lbseq;
run;

proc sort data=adlb2;
  by usubjid lbseq;
run;

data adlb3;
  length shift1 $20;
  merge adlb2(in=a) worst;
  by usubjid lbseq;
  if a;
  if not missing(bnrind) and not missing(anrind) and ady > 1 then
    shift1 = catx(" to ", put(bnrind, $nrindf.), put(anrind, $nrindf.));
run;

proc sort data=adlb3 out=adam.adlb(label="Laboratory Analysis Dataset"
          drop=lbtestcd lbtest lbstresn lbstresu lbstnrlo lbstnrhi lbnrind lbblfl);
  by usubjid paramn visitnum adt;
run;

%m_nobs(data=adam.adlb, mvar=nlbrec);
%put NOTE: ADLB has &nlbrec records.;
%m_dropwork(list=adlb0 adlb1 adlb2 adlb3 baseline post worst);
