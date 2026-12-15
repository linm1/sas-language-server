/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/sv.sas
* Purpose  : Subject visits from the visit dates of VS, LB and EX
* Input    : sdtm.vs sdtm.lb sdtm.ex sdtm.dm
* Output   : sdtm.sv
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";

proc sql;
  create table visits as
    select usubjid, visitnum, visit, vsdtc as dtc length=16
      from sdtm.vs
    union all
    select usubjid, visitnum, visit, lbdtc as dtc length=16
      from sdtm.lb
    union all
    select usubjid, visitnum, visit, exstdtc as dtc length=16
      from sdtm.ex;

  create table sv0 as
    select usubjid, visitnum, max(visit) as visit,
           min(substr(dtc, 1, 10)) as svstdtc length=10,
           max(substr(dtc, 1, 10)) as svendtc length=10
      from visits
      where dtc ne " "
      group by usubjid, visitnum
      order by usubjid, visitnum;
quit;

proc sort data=sdtm.dm out=dmkey(keep=usubjid rfstdtc);
  by usubjid;
run;

data sv1;
  length studyid $12 domain $2 svupdes $40;
  merge sv0(in=a) dmkey(in=b);
  by usubjid;
  if a and b;
  studyid = "&studyid";
  domain  = "SV";
  if visitnum ne floor(visitnum) then svupdes = "Unscheduled visit";

  %m_dtc2dt(dtc=rfstdtc, dt=rfstdt);
  %m_dtc2dt(dtc=svstdtc, dt=svstdt);
  %m_dtc2dt(dtc=svendtc, dt=svendt);
  if n(svstdt, rfstdt) = 2 then svstdy = svstdt - rfstdt + (svstdt >= rfstdt);
  if n(svendt, rfstdt) = 2 then svendy = svendt - rfstdt + (svendt >= rfstdt);
run;

data sdtm.sv(label="Subject Visits");
  set sv1;
  by usubjid visitnum;
  retain nvisit;
  if first.usubjid then nvisit = 0;
  nvisit + 1;
  if last.usubjid and nvisit < 2 then
    put "NOTE: Subject with a single visit " usubjid=;
  keep studyid domain usubjid visitnum visit svstdtc svendtc svstdy svendy svupdes;
run;
