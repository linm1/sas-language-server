/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/cm.sas
* Purpose  : SDTM CM
* Input    : raw.conmed sdtm.dm
* Output   : sdtm.cm
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";

proc sql;
  create table cm0 as
    select d.usubjid, d.rfstdtc, d.rfendtc, c.cmtrt, c.cmdecod, c.cmindc,
           c.cmstdtc, c.cmendtc, c.cmdose, c.cmdosu, c.cmroute
    from raw.conmed as c, sdtm.dm as d
    where c.subjid = d.subjid and not missing(c.cmtrt)
    order by d.usubjid, c.cmstdtc, c.cmtrt;
quit;

data cm1;
  length studyid $12 domain $2 cmstrf cmenrf $8 cmoccur $1;
  set cm0;
  studyid = "&studyid";
  domain  = "CM";
  cmtrt   = strip(upcase(cmtrt));
  cmroute = strip(upcase(cmroute));
  cmoccur = "Y";

  %m_dtc2dt(dtc=rfstdtc, dt=rfstdt);
  %m_dtc2dt(dtc=rfendtc, dt=rfendt);
  %m_dtc2dt(dtc=cmstdtc, dt=cmstdt, flg=cmstfl);
  %m_dtc2dt(dtc=cmendtc, dt=cmendt, flg=cmenfl);

  if not missing(cmstdt) and cmstdt < rfstdt then cmstrf = "BEFORE";
  else cmstrf = "DURING";
  if missing(cmendtc) then cmenrf = "ONGOING";
  else if cmendt > rfendt then cmenrf = "AFTER";
  else cmenrf = "DURING";

  if n(cmstdt, rfstdt) = 2 then cmstdy = cmstdt - rfstdt + (cmstdt >= rfstdt);
  if n(cmendt, rfstdt) = 2 then cmendy = cmendt - rfstdt + (cmendt >= rfstdt);
run;

proc sort data=cm1;
  by usubjid cmtrt cmstdtc;
run;

data cm2;
  set cm1;
  by usubjid cmtrt cmstdtc;
  if first.cmstdtc;
run;

data sdtm.cm(label="Concomitant Medications");
  set cm2;
  by usubjid;
  retain cmseq;
  if first.usubjid then cmseq = 0;
  cmseq + 1;
  keep studyid domain usubjid cmseq cmtrt cmdecod cmindc cmdose cmdosu cmroute
       cmstdtc cmendtc cmstdy cmendy cmstrf cmenrf cmoccur;
run;

proc sql noprint;
  select count(distinct usubjid), count(*)
    into :ncmsubj trimmed, :ncmrec trimmed
    from sdtm.cm;
quit;

%put NOTE: CM has &ncmrec records for &ncmsubj subjects.;
